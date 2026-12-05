use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock};
use tdlib_rs::enums::Update;
use tokio::sync::mpsc;

type SubscriberMap = Arc<RwLock<HashMap<i32, mpsc::UnboundedSender<Update>>>>;

static DISPATCHER: OnceLock<TdlibDispatcher> = OnceLock::new();

pub struct TdlibDispatcher {
    subscribers: SubscriberMap,
}

impl TdlibDispatcher {
    pub fn global() -> &'static Self {
        DISPATCHER.get_or_init(|| {
            let subscribers: SubscriberMap = Arc::new(RwLock::new(HashMap::new()));
            let subs_clone = Arc::clone(&subscribers);

            let _ = std::thread::Builder::new()
                .name("tdlib-receiver".to_string())
                .spawn(move || loop {
                    if let Some((update, client_id)) = tdlib_rs::receive() {
                        if let Ok(map) = subs_clone.read() {
                            if let Some(tx) = map.get(&client_id) {
                                let _ = tx.send(update);
                            }
                        }
                    }
                });

            Self { subscribers }
        })
    }

    pub fn register_client(&self, client_id: i32) -> mpsc::UnboundedReceiver<Update> {
        let (tx, rx) = mpsc::unbounded_channel();
        if let Ok(mut map) = self.subscribers.write() {
            map.insert(client_id, tx);
        }
        rx
    }

    pub fn unregister_client(&self, client_id: i32) {
        if let Ok(mut map) = self.subscribers.write() {
            map.remove(&client_id);
        }
    }
}
