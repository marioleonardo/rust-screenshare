//! La posta: inviti alle riunioni, con l'allegato per i calendari, e avvisi di messaggi non letti.

use lettre::message::{header::ContentType, Attachment, Mailbox, MultiPart, SinglePart};
use lettre::{Address, AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use std::time::Duration;
use video::chat::Meeting;

pub struct Mail {
    smtp: AsyncSmtpTransport<Tokio1Executor>,
    from: Address,
    /// Indirizzo pubblico di questo server, per il link.
    server: String,
}

#[derive(Clone, Copy, PartialEq)]
pub enum News {
    New,
    Changed,
    Cancelled,
}

pub fn valid(a: &str) -> bool {
    a.len() < 255 && a.parse::<Address>().is_ok()
}

impl Mail {
    pub fn new(url: &str, from: &str, server: &str) -> Result<Mail, String> {
        // L'errore non ripete l'indirizzo: contiene la password.
        let smtp = AsyncSmtpTransport::<Tokio1Executor>::from_url(url).map_err(|_| "SMTP_URL non valido")?;
        let smtp = smtp.timeout(Some(Duration::from_secs(20))).build();
        Ok(Mail { smtp, from: from.parse().map_err(|_| "SMTP_FROM non valido")?, server: server.into() })
    }

    /// Un messaggio a testa: nessuno vede gli indirizzi degli altri. Restituisce quanti non sono partiti.
    pub async fn invite(&self, m: &Meeting, to: &[String], news: News) -> usize {
        let mut failed = 0;
        for a in to {
            let one = Meeting { emails: vec![a.clone()], ..m.clone() };
            let r = match self.letter(&one, a, news) {
                Ok(l) => self.smtp.send(l).await.map(|_| ()).map_err(|e| e.to_string()),
                Err(e) => Err(e),
            };
            if let Err(e) = r {
                eprintln!("invito non spedito: {}", e.replace(a.as_str(), "[indirizzo]"));
                failed += 1;
            }
        }
        failed
    }

    /// Avvisa di messaggi non letti: dice chi ha scritto, mai cosa.
    pub async fn unread(&self, to: &str, from: &[String]) -> Result<(), String> {
        let names = from.join(", ");
        let text = format!(
            "Hai messaggi non letti da: {names}.\n\nPer leggerli apri l'app, oppure {}\n\nQuesto avviso si spegne in Impostazioni, Avvisi.\n",
            self.server
        );
        let e = |_| "indirizzo non valido".to_string();
        let m = Message::builder()
            .from(Mailbox::new(Some("Rustrovo".into()), self.from.clone()))
            .to(Mailbox::new(None, to.parse().map_err(e)?))
            .subject(format!("Messaggi non letti da {names}"))
            .header(ContentType::TEXT_PLAIN)
            .body(text)
            .map_err(|e| e.to_string())?;
        self.smtp.send(m).await.map(|_| ()).map_err(|e| e.to_string().replace(to, "[indirizzo]"))
    }

    fn letter(&self, m: &Meeting, to: &str, news: News) -> Result<Message, String> {
        let e = |e: &dyn std::fmt::Display| e.to_string();
        let what = match news {
            News::New => "Invito",
            News::Changed => "Riunione cambiata",
            News::Cancelled => "Riunione annullata",
        };
        let ics = m.ics(&self.server, Some(self.from.as_ref()), news == News::Cancelled);
        let mut text = match news {
            News::New => format!("{} ti invita a \"{}\".\n", m.by.name, m.title),
            News::Changed => format!("{} ha cambiato \"{}\".\n", m.by.name, m.title),
            News::Cancelled => format!("{} ha annullato \"{}\".\n", m.by.name, m.title),
        };
        if news != News::Cancelled {
            text += &format!("Dura {} minuti; giorno e ora sono nell'allegato, nel tuo fuso orario.\n", m.minutes);
            if !m.note.is_empty() {
                text += &format!("\n{}\n", m.note);
            }
            if let Some(u) = m.url(&self.server) {
                text += &format!("\nPer entrare apri questo link nel browser, senza account:\n{u}\n");
            } else {
                text += &format!("\nPer entrare apri l'app, oppure {} col tuo account.\n", self.server);
            }
        }
        let method = if news == News::Cancelled { "CANCEL" } else { "REQUEST" };
        let kind = ContentType::parse(&format!("text/calendar; charset=utf-8; method={method}")).map_err(|x| e(&x))?;
        let inline = SinglePart::builder().header(kind.clone()).body(ics.clone());
        let both = MultiPart::alternative().singlepart(SinglePart::plain(text)).singlepart(inline);
        let all = MultiPart::mixed().multipart(both).singlepart(Attachment::new("riunione.ics".into()).body(ics, kind));
        Message::builder()
            .from(Mailbox::new(Some(m.by.name.clone()), self.from.clone()))
            .to(Mailbox::new(None, to.parse().map_err(|x: lettre::address::AddressError| e(&x))?))
            .subject(format!("{what}: {}", m.title))
            .multipart(all)
            .map_err(|x| e(&x))
    }
}
