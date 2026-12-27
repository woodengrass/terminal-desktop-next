//! Text exchange independent of the Picker UI. Declare SOURCE and/or RECEIVER
//! in ipc.provides for servers, ipc.optional for clients. A source receives a
//! search string and returns a bounded page; a receiver decides how to insert
//! the selected text. Sending is never an instruction to execute it.
use crate::{Client, Message};
use serde::{Deserialize, Serialize};
use std::io;

pub const SOURCE: &str = "tdnext.text-source.v1";
pub const RECEIVER: &str = "tdnext.text-receiver.v1";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub text: String,
    #[serde(default)]
    pub preview: Option<String>,
}

pub fn search(client: &mut Client, source: u64, query: &str) -> io::Result<Vec<Entry>> {
    let entries: Vec<Entry> = client.call(SOURCE, source, query)?;
    // A receiver call has a larger envelope than a single-result reply.
    // Reserve space for both IDs even when the receiver changes after search.
    for entry in &entries {
        crate::wire::EncodedFrame::new(&crate::Frame::Request {
            id: u64::MAX,
            operation: crate::Operation::Call {
                key: RECEIVER.into(),
                instance: u64::MAX,
                value: serde_json::Value::String(entry.text.clone()),
            },
        })
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Text too large to send"))?;
    }
    Ok(entries)
}

/// Send once to the chosen instance. A timeout leaves delivery uncertain.
pub fn send(client: &mut Client, receiver: u64, text: &str) -> io::Result<()> {
    client.call(RECEIVER, receiver, text)
}

/// Register a dedicated companion. Return only matches for the query (empty
/// means initial choices), keeping the encoded reply below the 1 MiB frame cap.
pub fn serve_source(
    label: &str,
    search: impl FnMut(&str) -> io::Result<Vec<Entry>>,
) -> io::Result<()> {
    serve(SOURCE, label, search)
}

pub fn serve_receiver(label: &str, insert: impl FnMut(&str) -> io::Result<()>) -> io::Result<()> {
    serve(RECEIVER, label, insert)
}

fn serve<T: Serialize>(
    service: &str,
    label: &str,
    mut handle: impl FnMut(&str) -> io::Result<T>,
) -> io::Result<()> {
    let mut client = Client::connect()?;
    let _registration = client.provide(service, label)?;
    client.ready()?;
    loop {
        if let Message::Call { id, key, value } = client.next_message()? {
            let result = value
                .as_str()
                .filter(|_| key == service)
                .ok_or_else(|| io::Error::other("expected text"))
                .and_then(&mut handle);
            match client.reply(id, result.map_err(|err| err.to_string())) {
                Err(err) if err.kind() == io::ErrorKind::InvalidInput => {
                    client
                        .reply::<()>(id, Err("Result exceeds 1 MiB; narrow the search".into()))?;
                }
                result => result?,
            }
        }
    }
}
