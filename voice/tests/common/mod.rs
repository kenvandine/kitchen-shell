//! A stand-in for the homelab shopping list app: its v1 REST API, in memory.

use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tiny_http::{Header, Method, Request, Response, Server};

#[derive(Clone, Debug, PartialEq)]
struct Item {
    id: u32,
    name: String,
    quantity: String,
    checked: bool,
}

#[derive(Default)]
struct List {
    items: Vec<Item>,
    next_id: u32,
}

pub struct FakeList {
    list: Arc<Mutex<List>>,
    pub url: String,
}

impl FakeList {
    pub fn start() -> Self {
        let server = Server::http("127.0.0.1:0").unwrap();
        let url = format!("http://{}", server.server_addr());
        let list = Arc::new(Mutex::new(List::default()));
        let shared = list.clone();
        std::thread::spawn(move || {
            for request in server.incoming_requests() {
                serve(&mut shared.lock().unwrap(), request);
            }
        });
        FakeList { list, url }
    }

    /// The list in one line: "Milk (2 cartons), [x] Eggs".
    pub fn contents(&self) -> String {
        let list = self.list.lock().unwrap();
        let items: Vec<String> = list
            .items
            .iter()
            .map(|i| {
                let mut s = String::new();
                if i.checked {
                    s.push_str("[x] ");
                }
                s.push_str(&i.name);
                if !i.quantity.is_empty() {
                    s.push_str(&format!(" ({})", i.quantity));
                }
                s
            })
            .collect();
        items.join(", ")
    }
}

fn singular(s: &str) -> String {
    let words = s.to_lowercase();
    let words = words.split_whitespace();
    let words: Vec<&str> = words.map(|w| w.strip_suffix('s').unwrap_or(w)).collect();
    words.join(" ")
}

fn show(i: &Item) -> Value {
    json!({
        "id": i.id.to_string(), "name": i.name, "quantity": i.quantity,
        "section": "other", "checked": i.checked,
        "created_at": "2026-12-28T18:00:00Z", "updated_at": "2026-12-28T18:00:00Z"
    })
}

fn decode(s: &str) -> String {
    let mut out = Vec::new();
    let mut bytes = s.bytes();
    while let Some(b) = bytes.next() {
        out.push(match b {
            b'+' => b' ',
            b'%' => {
                let hex: Vec<u8> = bytes.by_ref().take(2).collect();
                u8::from_str_radix(std::str::from_utf8(&hex).unwrap(), 16).unwrap()
            }
            b => b,
        });
    }
    String::from_utf8(out).unwrap()
}

fn serve(list: &mut List, mut request: Request) {
    let mut body = String::new();
    request.as_reader().read_to_string(&mut body).unwrap();
    let is_json = request
        .headers()
        .iter()
        .any(|h| h.field.equiv("Content-Type") && h.value.as_str().starts_with("application/json"));
    let body: Value = serde_json::from_str(&body).unwrap_or_default();
    let url = request.url().to_string();
    let (path, query) = url.split_once('?').unwrap_or((&url, ""));
    let param = |name: &str| {
        query
            .split('&')
            .filter_map(|p| p.split_once('='))
            .find(|(k, _)| *k == name)
            .map(|(_, v)| decode(v))
    };
    let id = path
        .strip_prefix("/api/v1/items/")
        .and_then(|id| id.parse::<u32>().ok());

    let (status, answer) = match (request.method(), id) {
        (Method::Get, None) if path == "/api/v1/items" => {
            let mut found: Vec<&Item> = list
                .items
                .iter()
                .filter(|i| param("checked").is_none_or(|c| c == i.checked.to_string()))
                .collect();
            if let Some(name) = param("name").map(|n| singular(&n)) {
                found.retain(|i| singular(&i.name).contains(&name));
                found.sort_by_key(|i| singular(&i.name) != name);
            }
            let items: Vec<Value> = found.into_iter().map(show).collect();
            (200, json!({"revision": 1, "items": items}))
        }
        (Method::Post, None) if is_json => {
            let name = body["name"].as_str().unwrap().to_string();
            let quantity = body["quantity"].as_str();
            let key = singular(&name);
            match list.items.iter_mut().find(|i| singular(&i.name) == key) {
                Some(item) => {
                    let result = if item.checked { "restored" } else { "exists" };
                    item.checked = false;
                    if let Some(q) = quantity {
                        item.quantity = q.to_string();
                    }
                    (200, json!({"result": result, "item": show(item)}))
                }
                None => {
                    list.next_id += 1;
                    let item = Item {
                        id: list.next_id,
                        name,
                        quantity: quantity.unwrap_or_default().to_string(),
                        checked: false,
                    };
                    let answer = json!({"result": "added", "item": show(&item)});
                    list.items.push(item);
                    (201, answer)
                }
            }
        }
        (Method::Patch, Some(id)) if is_json => match list.items.iter_mut().find(|i| i.id == id) {
            Some(item) => {
                item.checked = body["checked"].as_bool().unwrap_or(item.checked);
                (200, json!({"item": show(item)}))
            }
            None => (404, json!({"error": "no such item"})),
        },
        (Method::Delete, Some(id)) => {
            list.items.retain(|i| i.id != id);
            (204, Value::Null)
        }
        (Method::Delete, None) => {
            let before = list.items.len();
            if param("all").as_deref() == Some("true") {
                list.items.clear();
            } else if param("checked").as_deref() == Some("true") {
                list.items.retain(|i| !i.checked);
            }
            (200, json!({"removed": before - list.items.len()}))
        }
        _ => (400, json!({"error": "bad request"})),
    };
    let text = if answer.is_null() {
        String::new()
    } else {
        answer.to_string()
    };
    let json = Header::from_bytes("Content-Type", "application/json").unwrap();
    let _ = request.respond(
        Response::from_string(text)
            .with_status_code(status)
            .with_header(json),
    );
}
