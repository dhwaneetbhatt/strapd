use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Instant,
};

use strapd_core::sanitize::Vault;

use crate::{
    protocol::Provider,
    session::{Redacted, Session},
    store::{Log, RETENTION, Store, Writer},
};

type Error = &'static str;
type SharedSession = Arc<Mutex<SessionState>>;

struct SessionState {
    session: Session,
    log: Option<Log>,
}

pub enum SessionMode {
    Header,
    Project(String),
    Process,
}

pub struct Registry {
    writer: Option<Writer>,
    store: Option<Store>,
    sessions: Mutex<HashMap<String, (Instant, SharedSession)>>,
    key: [u8; 32],
    mode: SessionMode,
}

impl Registry {
    pub fn new(store: Option<Store>, mode: SessionMode) -> Result<Self, Error> {
        let writer = store.as_ref().map(|_| Writer::new()).transpose()?;
        let mut key = [0; 32];
        getrandom::fill(&mut key).map_err(|_| "entropy unavailable")?;
        Ok(Self {
            writer,
            store,
            sessions: Mutex::default(),
            key,
            mode,
        })
    }

    pub fn redact<'a>(
        &self,
        id: Option<&str>,
        provider: Provider,
        input: &'a str,
    ) -> Result<Redacted<'a>, Error> {
        let state = self.session(id, provider)?;
        let mut state = state.lock().map_err(|_| "session unavailable")?;
        let SessionState { session, log } = &mut *state;
        if let Some(writer) = &self.writer {
            writer.check()?;
        }
        if let Some(log) = log.as_ref() {
            log.lock().map_err(|_| "vault unavailable")?.touch()?;
        }
        session.redact(provider, input, |old, new| {
            if let (Some(writer), Some(log)) = (&self.writer, log) {
                let record = new.encode_delta(old).map_err(|_| "vault delta failed")?;
                writer.append(log.clone(), record)?;
            }
            Ok(())
        })
    }

    pub fn prune(&self) -> Result<(), Error> {
        let mut sessions = self.sessions.lock().map_err(|_| "session unavailable")?;
        sessions.retain(|_, (used, session)| {
            used.elapsed() < RETENTION || Arc::strong_count(session) > 1
        });
        drop(sessions);
        if let Some(store) = &self.store {
            store.prune()?;
        }
        Ok(())
    }

    pub fn shutdown(&mut self) -> Result<(), Error> {
        self.writer.as_mut().map_or(Ok(()), Writer::finish)
    }

    fn session(&self, id: Option<&str>, provider: Provider) -> Result<SharedSession, Error> {
        let namespace = provider_namespace(provider);
        let key = match (&self.mode, id) {
            (SessionMode::Header, Some(id)) => Some(session_key(provider, id)),
            (SessionMode::Header, None) => return Err("missing session identifier"),
            (SessionMode::Project(project), None) => Some(project.clone()),
            (SessionMode::Process, None) => None,
            (_, Some(_)) => return Err("session identifier is not allowed in headerless mode"),
        };
        let mut sessions = self.sessions.lock().map_err(|_| "session unavailable")?;
        let index = key.as_deref().unwrap_or(namespace);
        if let Some((used, session)) = sessions.get_mut(index) {
            *used = Instant::now();
            return Ok(session.clone());
        }
        let (vault, log) = match (&self.store, &key) {
            (Some(store), Some(id)) => {
                let (vault, log) = store.load(id)?;
                (vault, Some(log))
            }
            _ => (Vault::default(), None),
        };
        let session = Arc::new(Mutex::new(SessionState {
            session: Session::new(vault, self.key),
            log,
        }));
        sessions.insert(index.to_owned(), (Instant::now(), session.clone()));
        Ok(session)
    }
}

pub fn session_key(provider: Provider, id: &str) -> String {
    format!("{}:session:{id}", provider_namespace(provider))
}

pub fn project_key(provider: Provider, path: &std::path::Path) -> String {
    let path = blake3::hash(path.as_os_str().as_encoded_bytes());
    format!("{}:project:{path}", provider_namespace(provider))
}

fn provider_namespace(provider: Provider) -> &'static str {
    match provider {
        Provider::Anthropic => "anthropic",
        Provider::Responses => "openai",
    }
}
