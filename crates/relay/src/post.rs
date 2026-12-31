//! La posta: ogni computer ha la sua casella, e un messaggio ci resta finché non dice di averlo.
//! In memoria, oppure su RabbitMQ se deve sopravvivere a un riavvio del server.

use futures_util::StreamExt;
use lapin::options::*;
use lapin::types::{AMQPValue, FieldTable};
use lapin::{BasicProperties, Channel, Connection, ConnectionProperties, Consumer};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

const KEEP: Duration = Duration::from_secs(30 * 24 * 3600);
const MAX: usize = 2000;
const WAIT: Duration = Duration::from_secs(10);

pub enum Post {
    Memory(Arc<Memory>),
    Rabbit(Box<Rabbit>),
}

#[derive(Default)]
pub struct Memory(Mutex<HashMap<String, Mailbox>>);

#[derive(Default)]
struct Mailbox {
    next: u64,
    items: BTreeMap<u64, (Instant, String)>,
    ring: Arc<Notify>,
}

pub struct Rabbit {
    uri: String,
    open: tokio::sync::Mutex<Option<(Connection, Channel)>>,
}

/// Una casella aperta. Lasciarla andare rimette a posto quello che non è stato confermato.
pub enum Inbox {
    Memory { all: Arc<Memory>, name: String, last: u64, ring: Arc<Notify> },
    Rabbit { channel: Box<Channel>, consumer: Box<Consumer> },
}

fn table() -> FieldTable {
    let mut t = FieldTable::default();
    let ms = KEEP.as_millis() as i64;
    t.insert("x-message-ttl".into(), AMQPValue::LongLongInt(ms));
    t.insert("x-expires".into(), AMQPValue::LongLongInt(ms));
    t.insert("x-max-length".into(), AMQPValue::LongLongInt(MAX as i64));
    t
}

fn text(e: lapin::Error) -> String {
    // L'indirizzo contiene la password: nei messaggi non deve finirci.
    format!("RabbitMQ non risponde ({})", e.to_string().split("amqp").next().unwrap_or("").trim())
}

impl Rabbit {
    async fn channel(&self) -> Result<Channel, String> {
        let mut o = self.open.lock().await;
        if let Some((_, c)) = o.as_ref().filter(|(l, c)| l.status().connected() && c.status().connected()) {
            return Ok(c.clone());
        }
        *o = None;
        let open = async {
            crate::client::tls();
            let l = Connection::connect(&self.uri, ConnectionProperties::default()).await?;
            let c = l.create_channel().await?;
            c.confirm_select(ConfirmSelectOptions::default()).await?;
            Ok((l, c))
        };
        let r = tokio::time::timeout(WAIT, open).await.map_err(|_| "RabbitMQ non risponde")?.map_err(text)?;
        let c = r.1.clone();
        *o = Some(r);
        Ok(c)
    }

    async fn put(&self, to: &str, data: &str) -> Result<(), String> {
        let c = self.channel().await?;
        let send = async {
            c.queue_declare(to.into(), QueueDeclareOptions::durable(), table()).await?;
            let kept = BasicProperties::default().with_delivery_mode(2);
            c.basic_publish("".into(), to.into(), BasicPublishOptions::default(), data.as_bytes(), kept).await?.await
        };
        tokio::time::timeout(WAIT, send).await.map_err(|_| "RabbitMQ non risponde")?.map_err(text).map(|_| ())
    }

    async fn open(&self, name: &str) -> Result<Inbox, String> {
        self.channel().await?;
        let open = async {
            // Un canale a testa: chiudendolo, quello che non è confermato torna in coda.
            let channel = match self.open.lock().await.as_ref() {
                Some((l, _)) => l.create_channel().await?,
                None => return Ok(None),
            };
            channel.basic_qos(50, BasicQosOptions::default()).await?;
            channel.queue_declare(name.into(), QueueDeclareOptions::durable(), table()).await?;
            let options = BasicConsumeOptions::default();
            let consumer = channel.basic_consume(name.into(), "".into(), options, FieldTable::default()).await?;
            Ok(Some(Inbox::Rabbit { channel: Box::new(channel), consumer: Box::new(consumer) }))
        };
        let r = tokio::time::timeout(WAIT, open).await.map_err(|_| "RabbitMQ non risponde")?.map_err(text)?;
        r.ok_or("RabbitMQ non risponde".into())
    }
}

impl Post {
    pub fn new(uri: Option<&str>) -> Post {
        match uri {
            Some(u) => Post::Rabbit(Box::new(Rabbit { uri: u.into(), open: Default::default() })),
            None => Post::Memory(Arc::default()),
        }
    }

    pub async fn put(&self, to: &str, data: &str) -> Result<(), String> {
        let all = match self {
            Post::Rabbit(r) => return r.put(to, data).await,
            Post::Memory(m) => m,
        };
        let mut all = all.0.lock().unwrap();
        let b = all.entry(to.into()).or_default();
        b.items.retain(|_, i| i.0.elapsed() < KEEP);
        if b.items.len() >= MAX {
            b.items.pop_first();
        }
        b.next += 1;
        b.items.insert(b.next, (Instant::now(), data.into()));
        b.ring.notify_waiters();
        Ok(())
    }

    /// Butta quello che c'è dentro.
    pub async fn clear(&self, name: &str) -> Result<(), String> {
        match self {
            Post::Rabbit(r) => {
                let c = r.channel().await?;
                let clear = c.queue_delete(name.into(), QueueDeleteOptions::default());
                tokio::time::timeout(WAIT, clear).await.map_err(|_| "RabbitMQ non risponde")?.map_err(text).map(|_| ())
            }
            Post::Memory(m) => {
                m.0.lock().unwrap().remove(name);
                Ok(())
            }
        }
    }

    pub async fn open(&self, name: &str) -> Result<Inbox, String> {
        match self {
            Post::Rabbit(r) => r.open(name).await,
            Post::Memory(m) => {
                let ring = m.0.lock().unwrap().entry(name.into()).or_default().ring.clone();
                Ok(Inbox::Memory { all: m.clone(), name: name.into(), last: 0, ring })
            }
        }
    }
}

impl Inbox {
    /// Il prossimo messaggio. None se la casella si è chiusa: va riaperta.
    pub async fn next(&mut self) -> Option<(u64, String)> {
        match self {
            Inbox::Memory { all, name, last, ring } => loop {
                // Prima ci si mette in ascolto, poi si guarda: così nulla passa inosservato.
                let rung = ring.notified();
                tokio::pin!(rung);
                rung.as_mut().enable();
                let found = {
                    let all = all.0.lock().unwrap();
                    let first = all.get(name).and_then(|b| b.items.range(*last + 1..).next());
                    first.map(|(n, i)| (*n, i.1.clone()))
                };
                if let Some(f) = found {
                    *last = f.0;
                    return Some(f);
                }
                rung.await;
            },
            Inbox::Rabbit { consumer, .. } => {
                let d = consumer.next().await?.ok()?;
                Some((d.delivery_tag, String::from_utf8_lossy(&d.data).into_owned()))
            }
        }
    }

    pub async fn got(&mut self, n: u64) {
        match self {
            Inbox::Memory { all, name, .. } => {
                if let Some(b) = all.0.lock().unwrap().get_mut(name) {
                    b.items.remove(&n);
                }
            }
            Inbox::Rabbit { channel, .. } => drop(channel.basic_ack(n, BasicAckOptions::default()).await),
        }
    }
}

impl Drop for Inbox {
    fn drop(&mut self) {
        if let Inbox::Rabbit { channel, .. } = self {
            let c = channel.clone();
            if let Ok(rt) = tokio::runtime::Handle::try_current() {
                rt.spawn(async move { drop(c.close(200, "".into()).await) });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn queue(p: Post) {
        let name = format!("prova-{:x}", rand::random::<u64>());
        p.put(&name, "uno").await.unwrap();
        p.put(&name, "due").await.unwrap();
        let mut a = p.open(&name).await.unwrap();
        let (n, t) = a.next().await.unwrap();
        assert_eq!(t, "uno");
        a.got(n).await;
        assert_eq!(a.next().await.unwrap().1, "due");
        drop(a);
        // "due" non è stato confermato: chi riapre lo ritrova.
        let mut b = p.open(&name).await.unwrap();
        let (n, t) = tokio::time::timeout(Duration::from_secs(5), b.next()).await.unwrap().unwrap();
        assert_eq!(t, "due");
        b.got(n).await;
        p.put(&name, "tre").await.unwrap();
        assert_eq!(b.next().await.unwrap().1, "tre");
    }

    #[tokio::test]
    async fn nulla_si_perde_prima_della_conferma() {
        queue(Post::new(None)).await;
        // Con AMQP_PROVA si prova anche un RabbitMQ vero.
        if let Ok(uri) = std::env::var("AMQP_PROVA") {
            queue(Post::new(Some(&uri))).await;
        }
    }
}
