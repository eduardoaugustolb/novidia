//! Typed event dispatch, including asynchronous listeners.

use novidia_cordis::{BoxFuture, Event, Plugin, Registry, SetupContext};
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, PartialEq)]
struct Ping(String);

impl Event for Ping {
    fn name() -> &'static str {
        "ping"
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Pong(String);

impl Event for Pong {
    fn name() -> &'static str {
        "pong"
    }
}

struct Listener {
    name: &'static str,
    seen: Arc<Mutex<Vec<String>>>,
}

impl Plugin for Listener {
    fn name(&self) -> &str {
        self.name
    }

    fn setup(&self, ctx: &mut SetupContext) -> novidia_cordis::Result<()> {
        let name = self.name;
        let seen = Arc::clone(&self.seen);
        ctx.on(move |ping: &Ping| {
            seen.lock()
                .expect("seen mutex poisoned")
                .push(format!("{name}:{}", ping.0));
        });

        let seen = Arc::clone(&self.seen);
        ctx.on(move |pong: &Pong| {
            seen.lock()
                .expect("seen mutex poisoned")
                .push(format!("{name}:{}", pong.0));
        });
        Ok(())
    }
}

struct AsyncListener {
    seen: Arc<Mutex<Vec<String>>>,
}

impl Plugin for AsyncListener {
    fn name(&self) -> &str {
        "async-listener"
    }

    fn setup(&self, ctx: &mut SetupContext) -> novidia_cordis::Result<()> {
        let seen = Arc::clone(&self.seen);
        ctx.on_async(move |ping: &Ping| -> BoxFuture<'static, ()> {
            let payload = ping.0.clone();
            let seen = Arc::clone(&seen);
            Box::pin(async move {
                seen.lock()
                    .expect("seen mutex poisoned")
                    .push(format!("async:{payload}"));
            })
        });
        Ok(())
    }
}

#[test]
fn listeners_run_in_registration_order_and_only_for_their_event_type() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut registry = Registry::new();

    registry
        .load(Box::new(Listener {
            name: "first",
            seen: Arc::clone(&seen),
        }))
        .expect("first listener loads");
    registry
        .load(Box::new(Listener {
            name: "second",
            seen: Arc::clone(&seen),
        }))
        .expect("second listener loads");

    registry.dispatch(&Ping("hello".to_owned()));

    assert_eq!(
        *seen.lock().expect("seen mutex poisoned"),
        vec!["first:hello".to_owned(), "second:hello".to_owned()]
    );
}

#[tokio::test]
async fn asynchronous_listeners_are_awaited_by_the_async_dispatch() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut registry = Registry::new();

    registry
        .load(Box::new(AsyncListener {
            seen: Arc::clone(&seen),
        }))
        .expect("async listener loads");

    registry.dispatch_async(Ping("hello".to_owned())).await;

    assert_eq!(
        *seen.lock().expect("seen mutex poisoned"),
        vec!["async:hello".to_owned()]
    );
}

#[tokio::test]
async fn unloading_a_plugin_removes_its_listeners() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut registry = Registry::new();

    registry
        .load(Box::new(Listener {
            name: "first",
            seen: Arc::clone(&seen),
        }))
        .expect("listener loads");

    registry.dispatch(&Ping("before".to_owned()));
    registry.unload("first").expect("listener unloads");
    registry.dispatch(&Ping("after".to_owned()));

    assert_eq!(
        *seen.lock().expect("seen mutex poisoned"),
        vec!["first:before".to_owned()]
    );
}

#[tokio::test]
async fn parallel_dispatch_runs_the_asynchronous_listeners() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut registry = Registry::new();

    registry
        .load(Box::new(AsyncListener {
            seen: Arc::clone(&seen),
        }))
        .expect("async listener loads");

    registry
        .dispatch_parallel(Ping("parallel".to_owned()))
        .await
        .expect("dispatch succeeds");

    assert_eq!(
        *seen.lock().expect("seen mutex poisoned"),
        vec!["async:parallel".to_owned()]
    );
}
