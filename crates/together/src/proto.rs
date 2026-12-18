//! The server's protobuf messages (`listentogether.proto` of the Kotlin app), converted to and
//! from JSON values by a small table of fields, so no code generator is needed.

use serde_json::{Map, Value, json};

#[derive(Clone, Copy)]
enum Kind {
    Str,
    I64,
    Bool,
    F32,
    Msg(&'static [Field]),
    RepeatedMsg(&'static [Field]),
    RepeatedStr,
}

type Field = (u32, &'static str, Kind);

const TRACK: &[Field] = &[
    (1, "id", Kind::Str),
    (2, "title", Kind::Str),
    (3, "artist", Kind::Str),
    (4, "album", Kind::Str),
    (5, "duration", Kind::I64),
    (6, "thumbnail", Kind::Str),
    (7, "suggested_by", Kind::Str),
];
const USER: &[Field] = &[
    (1, "user_id", Kind::Str),
    (2, "username", Kind::Str),
    (3, "is_host", Kind::Bool),
    (4, "is_connected", Kind::Bool),
];
const ROOM_STATE: &[Field] = &[
    (1, "room_code", Kind::Str),
    (2, "host_id", Kind::Str),
    (3, "users", Kind::RepeatedMsg(USER)),
    (4, "current_track", Kind::Msg(TRACK)),
    (5, "is_playing", Kind::Bool),
    (6, "position", Kind::I64),
    (7, "last_update", Kind::I64),
    (8, "volume", Kind::F32),
    (9, "queue", Kind::RepeatedMsg(TRACK)),
    (10, "allow_participant_control", Kind::Bool),
];
const PLAYBACK: &[Field] = &[
    (1, "action", Kind::Str),
    (2, "track_id", Kind::Str),
    (3, "position", Kind::I64),
    (4, "track_info", Kind::Msg(TRACK)),
    (5, "insert_next", Kind::Bool),
    (6, "queue", Kind::RepeatedMsg(TRACK)),
    (7, "queue_title", Kind::Str),
    (8, "volume", Kind::F32),
    (9, "server_time", Kind::I64),
];
const SYNC_STATE: &[Field] = &[
    (1, "current_track", Kind::Msg(TRACK)),
    (2, "is_playing", Kind::Bool),
    (3, "position", Kind::I64),
    (4, "last_update", Kind::I64),
    (5, "queue", Kind::RepeatedMsg(TRACK)),
    (6, "volume", Kind::F32),
];
const USER_ID_NAME: &[Field] = &[(1, "user_id", Kind::Str), (2, "username", Kind::Str)];
const USER_ID_REASON: &[Field] = &[(1, "user_id", Kind::Str), (2, "reason", Kind::Str)];
const REASON: &[Field] = &[(1, "reason", Kind::Str)];
const TRACK_ID: &[Field] = &[(1, "track_id", Kind::Str)];
const SETTINGS: &[Field] = &[(1, "allow_participant_control", Kind::Bool)];

/// Fields of each message type's payload. `None`: the payload is JSON text (chat) or unknown.
fn schema(message_type: &str) -> Option<&'static [Field]> {
    Some(match message_type {
        "create_room" => &[(1, "username", Kind::Str)],
        "join_room" => &[(1, "room_code", Kind::Str), (2, "username", Kind::Str)],
        "approve_join" => &[(1, "user_id", Kind::Str)],
        "reject_join" | "kick_user" => USER_ID_REASON,
        "playback_action" | "sync_playback" => PLAYBACK,
        "buffer_ready" | "buffer_complete" => TRACK_ID,
        "transfer_host" => &[(1, "new_host_id", Kind::Str)],
        "reconnect" => &[(1, "session_token", Kind::Str)],
        "update_room_settings" | "room_settings_changed" => SETTINGS,
        "room_created" => &[
            (1, "room_code", Kind::Str),
            (2, "user_id", Kind::Str),
            (3, "session_token", Kind::Str),
        ],
        "join_request" | "user_joined" | "user_left" | "user_reconnected" | "user_disconnected" => {
            USER_ID_NAME
        }
        "join_approved" => &[
            (1, "room_code", Kind::Str),
            (2, "user_id", Kind::Str),
            (3, "session_token", Kind::Str),
            (4, "state", Kind::Msg(ROOM_STATE)),
        ],
        "join_rejected" | "kicked" => REASON,
        "buffer_wait" => &[
            (1, "track_id", Kind::Str),
            (2, "waiting_for", Kind::RepeatedStr),
        ],
        "error" => &[(1, "code", Kind::Str), (2, "message", Kind::Str)],
        "host_changed" => &[
            (1, "new_host_id", Kind::Str),
            (2, "new_host_name", Kind::Str),
        ],
        "sync_state" => SYNC_STATE,
        "reconnected" => &[
            (1, "room_code", Kind::Str),
            (2, "user_id", Kind::Str),
            (3, "state", Kind::Msg(ROOM_STATE)),
            (4, "is_host", Kind::Bool),
        ],
        _ => return None,
    })
}

// ---- writing ----

fn varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn key(out: &mut Vec<u8>, field: u32, wire: u8) {
    varint(out, (u64::from(field) << 3) | u64::from(wire));
}

fn bytes(out: &mut Vec<u8>, field: u32, data: &[u8]) {
    key(out, field, 2);
    varint(out, data.len() as u64);
    out.extend_from_slice(data);
}

fn encode_fields(fields: &[Field], value: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    for (number, name, kind) in fields {
        let v = &value[*name];
        match kind {
            Kind::Str => {
                if let Some(s) = v.as_str().filter(|s| !s.is_empty()) {
                    bytes(&mut out, *number, s.as_bytes());
                }
            }
            Kind::I64 => {
                if let Some(n) = v.as_i64().filter(|n| *n != 0) {
                    key(&mut out, *number, 0);
                    varint(&mut out, n as u64);
                }
            }
            Kind::Bool => {
                if v.as_bool() == Some(true) {
                    key(&mut out, *number, 0);
                    out.push(1);
                }
            }
            Kind::F32 => {
                if let Some(f) = v.as_f64().filter(|f| *f != 0.0) {
                    key(&mut out, *number, 5);
                    out.extend_from_slice(&(f as f32).to_le_bytes());
                }
            }
            Kind::Msg(inner) => {
                if v.is_object() {
                    bytes(&mut out, *number, &encode_fields(inner, v));
                }
            }
            Kind::RepeatedMsg(inner) => {
                for item in v.as_array().into_iter().flatten() {
                    bytes(&mut out, *number, &encode_fields(inner, item));
                }
            }
            Kind::RepeatedStr => {
                for item in v.as_array().into_iter().flatten() {
                    if let Some(s) = item.as_str() {
                        bytes(&mut out, *number, s.as_bytes());
                    }
                }
            }
        }
    }
    out
}

/// The `Envelope { type, payload, compressed }` for a message.
pub fn encode(message_type: &str, payload: Option<&Value>) -> Vec<u8> {
    let body = match (payload, schema(message_type)) {
        (None, _) => Vec::new(),
        (Some(p), Some(fields)) => encode_fields(fields, p),
        (Some(p), None) => p.to_string().into_bytes(),
    };
    let mut out = Vec::new();
    bytes(&mut out, 1, message_type.as_bytes());
    if !body.is_empty() {
        bytes(&mut out, 2, &body);
    }
    out
}

// ---- reading ----

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl Reader<'_> {
    fn varint(&mut self) -> Option<u64> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let b = *self.data.get(self.pos)?;
            self.pos += 1;
            v |= u64::from(b & 0x7f) << shift;
            if b < 0x80 {
                return Some(v);
            }
        }
        None
    }

    fn take(&mut self, n: usize) -> Option<&[u8]> {
        let slice = self.data.get(self.pos..self.pos + n)?;
        self.pos += n;
        Some(slice)
    }

    /// Next `(field, wire value)`.
    fn next(&mut self) -> Option<(u32, Wire<'_>)> {
        if self.pos >= self.data.len() {
            return None;
        }
        let k = self.varint()?;
        let field = (k >> 3) as u32;
        let wire = match k & 7 {
            0 => Wire::Varint(self.varint()?),
            1 => Wire::Fixed(u64::from_le_bytes(self.take(8)?.try_into().ok()?)),
            2 => {
                let n = self.varint()? as usize;
                Wire::Bytes(self.take(n)?)
            }
            5 => Wire::Fixed(u64::from(u32::from_le_bytes(
                self.take(4)?.try_into().ok()?,
            ))),
            _ => return None,
        };
        Some((field, wire))
    }
}

enum Wire<'a> {
    Varint(u64),
    Fixed(u64),
    Bytes(&'a [u8]),
}

fn decode_fields(fields: &[Field], data: &[u8]) -> Value {
    let mut map = Map::new();
    for (_, name, kind) in fields {
        let empty = match kind {
            Kind::Str => json!(""),
            Kind::I64 => json!(0),
            Kind::Bool => json!(false),
            Kind::F32 => json!(0.0),
            Kind::Msg(_) => Value::Null,
            Kind::RepeatedMsg(_) | Kind::RepeatedStr => json!([]),
        };
        map.insert((*name).to_string(), empty);
    }
    let mut reader = Reader { data, pos: 0 };
    while let Some((number, wire)) = reader.next() {
        let Some((_, name, kind)) = fields.iter().find(|f| f.0 == number) else {
            continue;
        };
        let value = match (kind, wire) {
            (Kind::Str, Wire::Bytes(b)) => json!(String::from_utf8_lossy(b)),
            (Kind::I64, Wire::Varint(v)) => json!(v as i64),
            (Kind::Bool, Wire::Varint(v)) => json!(v != 0),
            (Kind::F32, Wire::Fixed(v)) => json!(f32::from_bits(v as u32)),
            (Kind::Msg(inner), Wire::Bytes(b)) => decode_fields(inner, b),
            (Kind::RepeatedMsg(inner), Wire::Bytes(b)) => {
                if let Some(list) = map.get_mut(*name).and_then(Value::as_array_mut) {
                    list.push(decode_fields(inner, b));
                }
                continue;
            }
            (Kind::RepeatedStr, Wire::Bytes(b)) => {
                if let Some(list) = map.get_mut(*name).and_then(Value::as_array_mut) {
                    list.push(json!(String::from_utf8_lossy(b)));
                }
                continue;
            }
            _ => continue,
        };
        map.insert((*name).to_string(), value);
    }
    Value::Object(map)
}

/// `(type, payload)` of an envelope; gzip payloads are unpacked.
pub fn decode(data: &[u8]) -> Option<(String, Value)> {
    let mut reader = Reader { data, pos: 0 };
    let (mut kind, mut body, mut compressed) = (String::new(), Vec::new(), false);
    while let Some((number, wire)) = reader.next() {
        match (number, wire) {
            (1, Wire::Bytes(b)) => kind = String::from_utf8_lossy(b).into_owned(),
            (2, Wire::Bytes(b)) => body = b.to_vec(),
            (3, Wire::Varint(v)) => compressed = v != 0,
            _ => {}
        }
    }
    if kind.is_empty() {
        return None;
    }
    if compressed || body.starts_with(&[0x1f, 0x8b]) {
        let mut plain = Vec::new();
        if std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(&body[..]), &mut plain)
            .is_ok()
        {
            body = plain;
        }
    }
    let payload = match schema(&kind) {
        Some(fields) => decode_fields(fields, &body),
        None => serde_json::from_slice(&body).unwrap_or(Value::Null),
    };
    Some((kind, payload))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_servers_error_reply() {
        // What the server answered to a JSON message during testing.
        let data = b"\x0a\x05error\x12\x29\x0a\x0finvalid_message\x12\x16Invalid message format";
        let (kind, payload) = decode(data).unwrap();
        assert_eq!(kind, "error");
        assert_eq!(payload["code"], "invalid_message");
        assert_eq!(payload["message"], "Invalid message format");
    }

    #[test]
    fn round_trips_a_room_state() {
        let payload = json!({
            "room_code": "ABC123", "user_id": "u2", "session_token": "t",
            "state": {
                "room_code": "ABC123", "host_id": "u1",
                "users": [ { "user_id": "u1", "username": "Ana", "is_host": true, "is_connected": true } ],
                "current_track": { "id": "kJQP7kiw5Fk", "title": "Despacito", "artist": "Luis Fonsi", "duration": 229000 },
                "is_playing": true, "position": 61000, "volume": 0.5
            }
        });
        let bytes = encode("join_approved", Some(&payload));
        let (kind, back) = decode(&bytes).unwrap();
        assert_eq!(kind, "join_approved");
        assert_eq!(back["state"]["users"][0]["username"], "Ana");
        assert_eq!(back["state"]["current_track"]["duration"], 229000);
        assert_eq!(back["state"]["position"], 61000);
        assert_eq!(back["state"]["volume"], 0.5);
        assert_eq!(back["state"]["queue"], json!([]));
        let chat = encode("chat", Some(&json!({ "message": "hola" })));
        assert_eq!(decode(&chat).unwrap().1["message"], "hola");
        assert_eq!(decode(&encode("ping", None)).unwrap().0, "ping");
    }
}
