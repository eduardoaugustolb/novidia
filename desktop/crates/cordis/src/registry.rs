//! Plugin registry: lifecycle, services, effects and event dispatch.

use crate::composition::PluginEntry;
use crate::error::{CordisError, Result};
use crate::event::{Event, EventBus, ListenerKind, erased_async_listener, erased_listener};
use crate::plugin::{LoadReport, Plugin, PluginResolver};
use crate::service::ServiceMap;
use std::any::{Any, TypeId};
use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard};

/// A reversible registration performed by a plugin.
type Effect = Box<dyn FnOnce() + Send + 'static>;

/// Record of a service published by a plugin, together with the value it
/// replaced so unloading restores the previous state.
struct ServiceEntry {
    type_id: TypeId,
    previous: Option<Box<dyn Any + Send + Sync>>,
}

/// Everything a registry owns while it is alive.
struct PluginRecord {
    id: Option<String>,
    name: String,
    requires: Vec<String>,
    provides: Vec<String>,
    effects: Vec<Effect>,
    services: Vec<ServiceEntry>,
    listeners: Vec<u64>,
}

#[derive(Default)]
struct Shared {
    services: ServiceMap,
    bus: EventBus,
    plugins: Vec<PluginRecord>,
}

/// Plugin registry.
///
/// The registry owns every registration performed by the plugins it loaded.
/// [`Registry::unload`] and [`Registry::dispose`] unwind those registrations
/// deterministically: effects run in reverse registration order and plugins
/// are unloaded in reverse load order.
#[derive(Clone, Default)]
pub struct Registry {
    shared: Arc<Mutex<Shared>>,
}

/// Listener registered by a plugin but not committed to the registry yet.
struct PendingListener {
    type_id: TypeId,
    kind: ListenerKind,
}

/// Context handed to a plugin while it is being set up.
///
/// Every registration is buffered until [`Plugin::setup`] returns
/// successfully. If the setup fails, the buffered effects are disposed in
/// reverse order and the buffered services and listeners are dropped, so a
/// failed plugin leaves no trace in the registry.
pub struct SetupContext {
    shared: Arc<Mutex<Shared>>,
    pending_services: Vec<(TypeId, Box<dyn Any + Send + Sync>)>,
    pending_effects: Vec<Effect>,
    pending_listeners: Vec<PendingListener>,
}

impl SetupContext {
    fn new(shared: Arc<Mutex<Shared>>) -> Self {
        Self {
            shared,
            pending_services: Vec::new(),
            pending_effects: Vec::new(),
            pending_listeners: Vec::new(),
        }
    }

    /// Publishes a service under its concrete type.
    ///
    /// The service is removed when the owning plugin is unloaded.
    pub fn provide<S: Send + Sync + 'static>(&mut self, service: S) {
        self.pending_services
            .push((TypeId::of::<S>(), Box::new(service)));
    }

    /// Registers a reversible effect, undone when the plugin is unloaded.
    ///
    /// Effects of a single plugin are undone in reverse registration order.
    pub fn effect(&mut self, dispose: impl FnOnce() + Send + 'static) {
        self.pending_effects.push(Box::new(dispose));
    }

    /// Registers a listener for the event type `E`.
    ///
    /// The listener is removed when the owning plugin is unloaded.
    pub fn on<E: Event>(&mut self, handler: impl Fn(&E) + Send + Sync + 'static) {
        self.pending_listeners.push(PendingListener {
            type_id: TypeId::of::<E>(),
            kind: ListenerKind::Sync(erased_listener(handler)),
        });
    }

    /// Registers an asynchronous listener for the event type `E`.
    ///
    /// The returned future must own the data it needs: the handler borrows the
    /// event only while building the future.
    pub fn on_async<E: Event>(
        &mut self,
        handler: impl Fn(&E) -> crate::event::BoxFuture<'static, ()> + Send + Sync + 'static,
    ) {
        self.pending_listeners.push(PendingListener {
            type_id: TypeId::of::<E>(),
            kind: ListenerKind::Async(erased_async_listener(handler)),
        });
    }

    /// Reads a service published by this plugin or by another one.
    ///
    /// Services published by the plugin itself are visible before the setup
    /// completes, so a plugin can consume what it just provided.
    pub fn get<S: Send + Sync + 'static + Clone>(&self) -> Option<S> {
        for (type_id, service) in &self.pending_services {
            if *type_id == TypeId::of::<S>()
                && let Some(service) = service.downcast_ref::<S>()
            {
                return Some(service.clone());
            }
        }
        self.lock().services.get::<S>().cloned()
    }

    /// Reports whether a service of type `S` is available.
    pub fn contains<S: Send + Sync + 'static>(&self) -> bool {
        let type_id = TypeId::of::<S>();
        self.pending_services
            .iter()
            .any(|(pending, _)| *pending == type_id)
            || self.lock().services.contains::<S>()
    }

    fn lock(&self) -> MutexGuard<'_, Shared> {
        self.shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Disposes the buffered effects of a failed setup, in reverse order.
    fn rollback(self) {
        for effect in self.pending_effects.into_iter().rev() {
            effect();
        }
    }

    /// Commits the buffered registrations to the registry.
    fn commit(self, record: &mut PluginRecord, shared: &mut Shared) {
        for (type_id, service) in self.pending_services {
            let previous = shared.services.insert_boxed(type_id, service);
            record.services.push(ServiceEntry { type_id, previous });
        }
        for listener in self.pending_listeners {
            let id = shared.bus.add(listener.type_id, listener.kind);
            record.listeners.push(id);
        }
        record.effects = self.pending_effects;
    }
}

impl Registry {
    /// Creates an empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, Shared> {
        self.shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Reads a service published by a loaded plugin.
    pub fn get<S: Send + Sync + 'static + Clone>(&self) -> Option<S> {
        self.lock().services.get::<S>().cloned()
    }

    /// Reports whether a service of type `S` is published.
    pub fn contains<S: Send + Sync + 'static>(&self) -> bool {
        self.lock().services.contains::<S>()
    }

    /// Names of the loaded plugins, in load order.
    pub fn plugin_names(&self) -> Vec<String> {
        self.lock()
            .plugins
            .iter()
            .map(|plugin| plugin.name.clone())
            .collect()
    }

    /// Reports whether a plugin with the given name is loaded.
    pub fn is_loaded(&self, name: &str) -> bool {
        self.lock().plugins.iter().any(|plugin| plugin.name == name)
    }

    /// Loads a plugin into the registry.
    ///
    /// When the setup fails, the effects registered by the plugin are disposed
    /// in reverse order and the plugin is not registered.
    pub fn load(&mut self, plugin: Box<dyn Plugin>) -> Result<()> {
        self.load_with_metadata(None, Vec::new(), Vec::new(), plugin)
    }

    /// Loads a plugin with the composition metadata used for dependency
    /// resolution and for unloading dependents.
    pub fn load_with_metadata(
        &mut self,
        id: Option<String>,
        requires: Vec<String>,
        provides: Vec<String>,
        plugin: Box<dyn Plugin>,
    ) -> Result<()> {
        let name = plugin.name().to_owned();
        {
            let shared = self.lock();
            if shared.plugins.iter().any(|loaded| loaded.name == name) {
                return Err(CordisError::DuplicatePlugin(name));
            }
        }

        let mut context = SetupContext::new(Arc::clone(&self.shared));
        if let Err(error) = plugin.setup(&mut context) {
            context.rollback();
            return Err(CordisError::PluginSetup {
                plugin: name,
                source: Box::new(error),
            });
        }

        let mut shared = self.lock();
        let mut record = PluginRecord {
            id,
            name,
            requires,
            provides,
            effects: Vec::new(),
            services: Vec::new(),
            listeners: Vec::new(),
        };
        context.commit(&mut record, &mut shared);
        shared.plugins.push(record);
        Ok(())
    }

    /// Loads a whole composition.
    ///
    /// Plugins are loaded one by one; a plugin that fails to start does not
    /// prevent the remaining plugins from loading and is reported in the
    /// returned [`LoadReport`].
    pub fn load_entries(
        &mut self,
        entries: &[PluginEntry],
        resolver: &mut dyn PluginResolver,
    ) -> LoadReport {
        let mut report = LoadReport::default();
        for entry in entries {
            if entry.disabled {
                continue;
            }
            let plugin = match resolver.resolve(entry) {
                Ok(Some(plugin)) => plugin,
                Ok(None) => continue,
                Err(error) => {
                    report.failures.push(crate::plugin::PluginFailure {
                        name: entry.name.clone(),
                        source: error,
                    });
                    continue;
                }
            };
            let name = plugin.name().to_owned();
            match self.load_with_metadata(
                entry.id.clone(),
                entry.requires.clone(),
                entry.provides.clone(),
                plugin,
            ) {
                Ok(()) => report.loaded.push(name),
                Err(error) => report.failures.push(crate::plugin::PluginFailure {
                    name: entry.name.clone(),
                    source: error,
                }),
            }
        }
        report
    }

    /// Unloads a plugin and every plugin that depends on it.
    ///
    /// Effects run in reverse registration order, listeners are removed and
    /// services are restored to the value they had before the plugin
    /// published them.
    pub fn unload(&mut self, name: &str) -> Result<()> {
        loop {
            let next = {
                let shared = self.lock();
                let Some(target) = shared.plugins.iter().position(|plugin| plugin.name == name)
                else {
                    return Err(CordisError::PluginNotFound(name.to_owned()));
                };
                let closure = dependent_closure(&shared, target);
                closure.into_iter().max().unwrap_or(target)
            };
            self.unload_at(next);
            if self.lock().plugins.iter().all(|plugin| plugin.name != name) {
                break;
            }
        }
        Ok(())
    }

    /// Removes a plugin record and unwinds its registrations.
    fn unload_at(&mut self, index: usize) {
        let record = {
            let mut shared = self.lock();
            if index >= shared.plugins.len() {
                return;
            }
            shared.plugins.remove(index)
        };

        for effect in record.effects.into_iter().rev() {
            effect();
        }

        let mut shared = self.lock();
        for listener in record.listeners {
            shared.bus.remove(listener);
        }
        for service in record.services {
            shared.services.remove_type(&service.type_id);
            if let Some(previous) = service.previous {
                shared.services.insert_boxed(service.type_id, previous);
            }
        }
    }

    /// Unloads every plugin, in reverse load order.
    pub fn dispose(&mut self) {
        loop {
            let last = {
                let shared = self.lock();
                shared.plugins.len().checked_sub(1)
            };
            match last {
                Some(index) => self.unload_at(index),
                None => break,
            }
        }
    }

    /// Dispatches an event to the listeners registered for its type.
    ///
    /// Listeners run in registration order. Asynchronous listeners are
    /// ignored by this synchronous dispatch; use [`Registry::dispatch_async`]
    /// for them.
    pub fn dispatch<E: Event>(&self, event: &E) {
        let listeners = {
            let shared = self.lock();
            shared.bus.listeners(TypeId::of::<E>())
        };
        let erased: &dyn Any = event;
        for listener in listeners {
            if let ListenerKind::Sync(listener) = listener {
                listener.call(erased);
            }
        }
    }

    /// Dispatches an event and awaits the asynchronous listeners.
    ///
    /// Listeners run in registration order; each asynchronous listener is
    /// awaited before the next one starts.
    pub async fn dispatch_async<E: Event>(&self, event: E) {
        let listeners = {
            let shared = self.lock();
            shared.bus.listeners(TypeId::of::<E>())
        };
        let erased: &dyn Any = &event;
        for listener in listeners {
            match listener {
                ListenerKind::Sync(listener) => listener.call(erased),
                ListenerKind::Async(listener) => listener.call(erased).await,
            }
        }
    }

    /// Dispatches an event and runs the asynchronous listeners concurrently.
    ///
    /// Synchronous listeners run first, in registration order; the
    /// asynchronous listeners are then spawned as tokio tasks and awaited
    /// together. A listener that panics is reported as an error.
    pub async fn dispatch_parallel<E: Event>(&self, event: E) -> Result<()> {
        let listeners = {
            let shared = self.lock();
            shared.bus.listeners(TypeId::of::<E>())
        };
        let erased: &dyn Any = &event;
        let mut tasks = tokio::task::JoinSet::new();
        for listener in listeners {
            match listener {
                ListenerKind::Sync(listener) => listener.call(erased),
                ListenerKind::Async(listener) => {
                    tasks.spawn(listener.call(erased));
                }
            }
        }
        while let Some(joined) = tasks.join_next().await {
            if joined.is_err() {
                return Err(CordisError::ListenerPanicked { event: E::name() });
            }
        }
        Ok(())
    }
}

/// Ids of the plugins that transitively depend on the plugin at `target`.
fn dependent_closure(shared: &Shared, target: usize) -> HashSet<usize> {
    let mut available: HashSet<String> = shared.plugins[target]
        .id
        .iter()
        .cloned()
        .chain(shared.plugins[target].provides.iter().cloned())
        .collect();
    let mut closure = HashSet::new();
    loop {
        let mut changed = false;
        for (index, plugin) in shared.plugins.iter().enumerate() {
            if closure.contains(&index) {
                continue;
            }
            if plugin
                .requires
                .iter()
                .any(|requirement| available.contains(requirement))
            {
                closure.insert(index);
                available.extend(plugin.id.iter().cloned());
                available.extend(plugin.provides.iter().cloned());
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    closure
}
