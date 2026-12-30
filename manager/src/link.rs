//! Between the window and the service: orders go out, what happens comes in. Both in threads of
//! their own, so that the window never waits.
use async_channel::{Receiver, Sender, unbounded};
use desklab_api::client::Client;
use desklab_api::{Change, Create, Event, Problem, Start, Stop, Vm, Window, session_env};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub enum Order {
    Start(String, Start),
    Stop(String, Stop),
    Window(String),
    Create(Create),
    Change(String, Change),
    Delete(String),
    /// Make the disk's present state the one to go back to.
    Save(String),
    GoBack(String),
}

impl Order {
    /// The VM it is about.
    pub fn name(&self) -> &str {
        match self {
            Order::Start(n, _) | Order::Stop(n, _) | Order::Window(n) | Order::Change(n, _) | Order::Delete(n)
            | Order::Save(n) | Order::GoBack(n) => n,
            Order::Create(c) => &c.name,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Update {
    Event(Event),
    /// A VM was made or its settings were changed, as asked.
    Saved(Box<Vm>),
    /// The service refused an order for this VM.
    Refused(String, Problem),
    /// No connection; it is tried again.
    Lost(Problem),
}

pub fn connect(client: Client) -> (Sender<Order>, Receiver<Update>) {
    let (orders, todo) = unbounded::<Order>();
    let (tell, updates) = unbounded();
    let (c, t) = (client.clone(), tell.clone());
    std::thread::spawn(move || {
        while let Ok(order) = todo.recv_blocking() {
            let done = |_: Vm| None;
            let saved = |v: Vm| Some(Update::Saved(Box::new(v)));
            let name = order.name().to_owned();
            let at = |what: &str| format!("vms/{name}/{what}");
            let answer = match &order {
                // Windows open on this desktop, wherever the service was started from.
                Order::Start(_, body) => c.post(&at("start"), &Start { env: session_env(), ..body.clone() }).map(done),
                Order::Stop(_, body) => c.post(&at("stop"), body).map(done),
                Order::Window(_) => c.post(&at("window"), &Window { env: session_env(), frame_log: None }).map(done),
                Order::Save(_) => c.post(&at("checkpoint"), &()).map(done),
                Order::GoBack(_) => c.post(&at("reset"), &()).map(done),
                Order::Delete(n) => c.delete(&format!("vms/{n}")).map(|()| None),
                Order::Create(body) => c.post("vms", body).map(saved),
                Order::Change(n, body) => c.patch(&format!("vms/{n}"), body).map(saved),
            };
            if let Some(u) = answer.unwrap_or_else(|p| Some(Update::Refused(name, p))) { let _ = t.send_blocking(u); }
        }
    });
    std::thread::spawn(move || {
        while !tell.is_closed() {
            if let Err(p) = client.events(|e| tell.send_blocking(Update::Event(e)).is_ok()) {
                let _ = tell.send_blocking(Update::Lost(p));
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
    (orders, updates)
}
