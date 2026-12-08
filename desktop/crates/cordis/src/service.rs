//! Type indexed service storage.

use std::any::{Any, TypeId};
use std::collections::HashMap;

/// Storage for services published by plugins.
///
/// Services are addressed by their concrete Rust type, so a consumer retrieves
/// the exact implementation it expects without relying on string keys.
#[derive(Default)]
pub struct ServiceMap {
    services: HashMap<TypeId, Box<dyn Any + Send + Sync>>,
}

impl ServiceMap {
    /// Creates an empty service map.
    pub fn new() -> Self {
        Self {
            services: HashMap::new(),
        }
    }

    /// Publishes a service, returning the value it replaced, if any.
    pub fn insert<S: Send + Sync + 'static>(
        &mut self,
        service: S,
    ) -> Option<Box<dyn Any + Send + Sync>> {
        self.insert_boxed(TypeId::of::<S>(), Box::new(service))
    }

    /// Publishes an already type-erased service, returning the replaced value.
    pub(crate) fn insert_boxed(
        &mut self,
        type_id: TypeId,
        service: Box<dyn Any + Send + Sync>,
    ) -> Option<Box<dyn Any + Send + Sync>> {
        self.services.insert(type_id, service)
    }

    /// Borrows the service registered for `S`, if present.
    pub fn get<S: Send + Sync + 'static>(&self) -> Option<&S> {
        self.services
            .get(&TypeId::of::<S>())
            .and_then(|service| service.downcast_ref::<S>())
    }

    /// Removes the service registered for `S`, if present.
    pub fn remove<S: Send + Sync + 'static>(&mut self) -> Option<S> {
        self.services
            .remove(&TypeId::of::<S>())
            .and_then(|service| service.downcast::<S>().ok())
            .map(|service| *service)
    }

    /// Removes the service registered under `type_id`, if present.
    pub(crate) fn remove_type(&mut self, type_id: &TypeId) -> Option<Box<dyn Any + Send + Sync>> {
        self.services.remove(type_id)
    }

    /// Reports whether a service of type `S` is registered.
    pub fn contains<S: Send + Sync + 'static>(&self) -> bool {
        self.services.contains_key(&TypeId::of::<S>())
    }

    /// Number of registered services.
    pub fn len(&self) -> usize {
        self.services.len()
    }

    /// Reports whether no service is registered.
    pub fn is_empty(&self) -> bool {
        self.services.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::ServiceMap;

    #[derive(Clone, Debug, PartialEq)]
    struct Counter(u32);

    #[derive(Debug, PartialEq)]
    struct Label(String);

    #[test]
    fn services_are_found_by_their_type() {
        let mut services = ServiceMap::new();
        services.insert(Counter(3));

        assert!(services.contains::<Counter>());
        assert!(!services.contains::<Label>());
        assert_eq!(services.get::<Counter>(), Some(&Counter(3)));
        assert_eq!(services.len(), 1);
    }

    #[test]
    fn removing_a_service_returns_the_stored_value() {
        let mut services = ServiceMap::new();
        services.insert(Counter(7));

        assert_eq!(services.remove::<Counter>(), Some(Counter(7)));
        assert!(services.is_empty());
    }
}
