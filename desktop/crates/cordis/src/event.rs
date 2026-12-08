//! Typed event bus.
//!
//! Events are dispatched by concrete type: a listener registered for `E` only
//! observes events of type `E`. Internally the bus stores type-erased
//! listeners and restores the concrete type before calling them, so the
//! public API stays fully typed without requiring `Any` at call sites.

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// Boxed future returned by asynchronous event handlers.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A typed event that can be observed through [`crate::Registry::dispatch`].
///
/// The trait deliberately does not require `Clone`: handlers that need to keep
/// data after the dispatch must copy what they need.
pub trait Event: Any + Send + Sync + 'static {
    /// Stable name of the event, used for diagnostics and logging.
    fn name() -> &'static str
    where
        Self: Sized;
}

/// Handler of an asynchronous event listener.
pub(crate) type AsyncHandler<E> = Box<dyn Fn(&E) -> BoxFuture<'static, ()> + Send + Sync>;

/// Type-erased synchronous listener.
pub(crate) trait ErasedListener: Send + Sync {
    fn call(&self, event: &dyn Any);
}

/// Type-erased asynchronous listener.
pub(crate) trait ErasedAsyncListener: Send + Sync {
    fn call(&self, event: &dyn Any) -> BoxFuture<'static, ()>;
}

/// Wraps a typed handler into its type-erased representation.
pub(crate) fn erased_listener<E: Event>(
    handler: impl Fn(&E) + Send + Sync + 'static,
) -> Arc<dyn ErasedListener> {
    Arc::new(TypedListener {
        handler: Box::new(handler),
    })
}

/// Wraps a typed asynchronous handler into its type-erased representation.
pub(crate) fn erased_async_listener<E: Event>(
    handler: impl Fn(&E) -> BoxFuture<'static, ()> + Send + Sync + 'static,
) -> Arc<dyn ErasedAsyncListener> {
    Arc::new(TypedAsyncListener {
        handler: Box::new(handler),
    })
}

struct TypedListener<E: Event> {
    handler: Box<dyn Fn(&E) + Send + Sync>,
}

impl<E: Event> ErasedListener for TypedListener<E> {
    fn call(&self, event: &dyn Any) {
        if let Some(event) = event.downcast_ref::<E>() {
            (self.handler)(event);
        }
    }
}

struct TypedAsyncListener<E: Event> {
    handler: AsyncHandler<E>,
}

impl<E: Event> ErasedAsyncListener for TypedAsyncListener<E> {
    fn call(&self, event: &dyn Any) -> BoxFuture<'static, ()> {
        match event.downcast_ref::<E>() {
            Some(event) => (self.handler)(event),
            None => Box::pin(async {}),
        }
    }
}

/// A listener registered on the bus.
pub(crate) enum ListenerKind {
    /// Listener invoked synchronously.
    Sync(Arc<dyn ErasedListener>),
    /// Listener invoked by asynchronous dispatch.
    Async(Arc<dyn ErasedAsyncListener>),
}

impl Clone for ListenerKind {
    fn clone(&self) -> Self {
        match self {
            Self::Sync(listener) => Self::Sync(Arc::clone(listener)),
            Self::Async(listener) => Self::Async(Arc::clone(listener)),
        }
    }
}

struct BusEntry {
    id: u64,
    kind: ListenerKind,
}

/// Registry of event listeners indexed by event type.
#[derive(Default)]
pub(crate) struct EventBus {
    by_type: HashMap<TypeId, Vec<BusEntry>>,
    next_id: u64,
}

impl EventBus {
    /// Registers a listener and returns its removal handle.
    pub(crate) fn add(&mut self, type_id: TypeId, kind: ListenerKind) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        self.by_type
            .entry(type_id)
            .or_default()
            .push(BusEntry { id, kind });
        id
    }

    /// Removes a listener by handle.
    pub(crate) fn remove(&mut self, id: u64) {
        for entries in self.by_type.values_mut() {
            entries.retain(|entry| entry.id != id);
        }
    }

    /// Snapshot of the listeners registered for `type_id`, in registration order.
    pub(crate) fn listeners(&self, type_id: TypeId) -> Vec<ListenerKind> {
        self.by_type
            .get(&type_id)
            .map(|entries| entries.iter().map(|entry| entry.kind.clone()).collect())
            .unwrap_or_default()
    }
}
