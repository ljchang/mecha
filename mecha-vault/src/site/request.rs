//! A request the owner can read whole. Only Chrome's byte entries count.
//! A kind is derived again on every match. Ambiguous data earns no kind,
//! since a server could follow a different reading of the same bytes.

use crate::Digest;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

mod graphql;

const LIMIT: usize = 64 * 1024;
pub(crate) const MAX_ALLOWED: usize = 40;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Allowed {
    method: String,
    host: String,
    path: String,
    content_type: String,
    search: String,
    pattern: Pattern,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Pattern {
    Empty,
    Graphql(String),
    Json(String),
    Form(String),
}

impl Allowed {
    /// Whether it names an operation the vault was never shown. A site's
    /// reads are often sent so, and its changes are too.
    fn unread(&self) -> bool {
        matches!(&self.pattern, Pattern::Graphql(fixed)
            if serde_json::from_str::<Value>(fixed).map_or(true, |v| v.get("query").is_none()))
    }

    pub(crate) fn words(&self) -> String {
        let body = match &self.pattern {
            Pattern::Empty => "no body".into(),
            Pattern::Graphql(fixed) if self.unread() => format!(
                "a stored GraphQL operation {fixed} with any variables. \
                 The site did not send its text, so it may change something"
            ),
            Pattern::Graphql(fixed) => format!("GraphQL {fixed} with any variables"),
            Pattern::Json(shape) => format!("JSON {shape} with any numbers"),
            Pattern::Form(shape) => format!("form {shape} with any numbers"),
        };
        let search = if self.search.is_empty() {
            "no search".into()
        } else {
            format!("search {} with any numbers", self.search)
        };
        format!(
            "{} https://{}{} ({:?}), {search}, {body}",
            self.method, self.host, self.path, self.content_type
        )
    }
}

#[derive(Clone)]
pub(crate) struct Write {
    pub method: String,
    pub address: String,
    pub host: String,
    pub path: String,
    pub content_type: String,
    pub body: String,
    decoded: Body,
}

#[derive(Clone)]
enum Body {
    Empty,
    Json(Value),
    Form(Vec<(String, String)>),
    Text,
}

fn header<'a>(request: &'a Value, key: &str) -> Option<&'a str> {
    let Some(headers) = request.get("headers") else {
        return Some("");
    };
    let mut matching = headers
        .as_object()?
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case(key));
    let Some((_, value)) = matching.next() else {
        return Some("");
    };
    let value = value.as_str()?;
    (matching.next().is_none() && !value.contains(['\r', '\n'])).then_some(value)
}

fn bytes(request: &Value) -> Option<String> {
    let mut body = Vec::new();
    let present = request
        .get("hasPostData")
        .map_or(Some(false), Value::as_bool)?;
    if let Some(entries) = request.get("postDataEntries") {
        for entry in entries.as_array()? {
            let part = entry["bytes"].as_str()?;
            if part.len() > LIMIT.div_ceil(3) * 4 {
                return None;
            }
            base64::engine::general_purpose::STANDARD
                .decode_vec(part, &mut body)
                .ok()?;
            if body.len() > LIMIT {
                return None;
            }
        }
    }
    if (present || request.get("postData").is_some()) && body.is_empty() {
        return None;
    }
    if !header(request, "content-encoding")?.is_empty() {
        return None;
    }
    let length = header(request, "content-length")?;
    if !length.is_empty() && length.parse::<usize>().ok()? != body.len() {
        return None;
    }
    let body = String::from_utf8(body).ok()?;
    if request
        .get("postData")
        .is_some_and(|v| v.as_str() != Some(&body))
    {
        return None;
    }
    (!body.contains(|c: char| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))).then_some(body)
}

fn unescape(s: &str, strict: bool) -> Option<String> {
    let mut out = Vec::with_capacity(s.len());
    let mut it = s.bytes();
    while let Some(b) = it.next() {
        if b == b'%' {
            let mut look = it.clone();
            let mut digit = || (look.next()? as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (digit(), digit()) {
                out.push((hi * 16 + lo) as u8);
                it = look;
                continue;
            }
            if strict {
                return None;
            }
        }
        out.push(if b == b'+' { b' ' } else { b });
    }
    if strict {
        String::from_utf8(out).ok()
    } else {
        Some(String::from_utf8_lossy(&out).into_owned())
    }
}

fn form(s: &str) -> Option<Vec<(String, String)>> {
    s.split('&')
        .map(|field| {
            let (key, value) = field.split_once('=').unwrap_or((field, ""));
            Some((unescape(key, true)?, unescape(value, true)?))
        })
        .collect()
}

fn form_pattern(raw: &str) -> Option<String> {
    if raw.contains(';') || raw.split('&').any(|f| !f.contains('=')) {
        return None;
    }
    let mut fields = BTreeMap::new();
    for (key, value) in form(raw)? {
        if key.is_empty() || key.contains(['[', ']', '\0']) || value.contains('\0') {
            return None;
        }
        let value = match serde_json::from_str::<serde_json::Number>(&value) {
            Ok(_) if value.trim() == value => json!(0),
            _ => Value::String(value),
        };
        if fields.insert(key, value).is_some() {
            return None;
        }
    }
    serde_json::to_string(&fields).ok()
}

// Each member has one colon outside a string. If the parser merged even
// one pair of names, including escaped names nested in arrays, one is lost.
fn members(v: &Value) -> usize {
    match v {
        Value::Object(map) => map.len() + map.values().map(members).sum::<usize>(),
        Value::Array(items) => items.iter().map(members).sum(),
        _ => 0,
    }
}

fn unique(text: &str, value: &Value) -> bool {
    let mut quoted = false;
    let mut count = 0;
    let mut bytes = text.bytes();
    while let Some(b) = bytes.next() {
        match b {
            b'\\' => {
                bytes.next();
            }
            b'"' => quoted = !quoted,
            b':' if !quoted => count += 1,
            _ => {}
        }
    }
    count == members(value)
}

fn shape(v: &mut Value, fixed: bool) -> Option<()> {
    match v {
        Value::Object(map) => {
            map.sort_keys();
            for item in map.values_mut() {
                shape(item, fixed)?;
            }
        }
        Value::Array(items) => {
            for item in items {
                shape(item, fixed)?;
            }
        }
        Value::Number(n) if fixed && n.is_f64() => return None,
        Value::Number(_) if !fixed => *v = json!(0),
        _ => {}
    }
    Some(())
}

/// Whether an object is a GraphQL request, whatever its query says.
fn operation(value: &Value) -> bool {
    value.get("query").is_some_and(Value::is_string)
        || value.pointer("/extensions/persistedQuery").is_some()
}

/// Whether something within is an operation that is not read as a query. A
/// word that is searched for has no brace.
fn hides_a_change(value: &Value) -> bool {
    match value {
        Value::Object(of) => {
            let query = of.get("query").and_then(Value::as_str);
            query.is_some_and(|q| q.contains('{') && !graphql::queries(q))
                || value.pointer("/extensions/persistedQuery").is_some()
                || of.values().any(hides_a_change)
        }
        Value::Array(of) => of.iter().any(hides_a_change),
        _ => false,
    }
}

fn pattern(mut value: Value) -> Option<Pattern> {
    // Several operations sent as one list. Any of them could be a mutation
    // whose numbers a JSON pattern would leave free.
    if value
        .as_array()
        .is_some_and(|all| all.iter().any(operation))
    {
        return None;
    }
    if let Some(object) = value.as_object_mut() {
        let persisted = object
            .get("extensions")
            .and_then(|e| e.get("persistedQuery"))
            .is_some();
        if object.contains_key("query") || persisted {
            if let Some(query) = object.get("query") {
                if !graphql::queries(query.as_str()?) {
                    return None;
                }
            }
            object.remove("variables");
            shape(&mut value, true)?;
            return Some(Pattern::Graphql(value.to_string()));
        }
    }
    if hides_a_change(&value) {
        return None;
    }
    shape(&mut value, false)?;
    Some(Pattern::Json(value.to_string()))
}

impl Write {
    pub fn read(request: &Value) -> Option<Self> {
        let method = request["method"].as_str()?;
        let address = request["url"].as_str()?;
        let url = reqwest::Url::parse(address).ok()?;
        if method.is_empty()
            || !method.bytes().all(|b| b.is_ascii_graphic())
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
            || address.len() > LIMIT
        {
            return None;
        }
        // The site would follow another method than the one shown.
        for key in [
            "x-http-method-override",
            "x-http-method",
            "x-method-override",
        ] {
            if !header(request, key)?.is_empty() {
                return None;
            }
        }
        let content_type = header(request, "content-type")?;
        let lower = content_type.to_ascii_lowercase();
        let mut parts = lower.split(';').map(str::trim);
        let mime = parts.next()?;
        let body = bytes(request)?;
        let decoded = if body.is_empty() {
            Body::Empty
        } else {
            if let Some(param) = parts.next() {
                let (key, val) = param.split_once('=')?;
                if key.trim() != "charset"
                    || !matches!(val.trim(), "utf-8" | "\"utf-8\"")
                    || parts.next().is_some()
                {
                    return None;
                }
            }
            match mime {
                "application/json" => {
                    let v = serde_json::from_str(&body).ok()?;
                    if !unique(&body, &v) {
                        return None;
                    }
                    Body::Json(v)
                }
                "application/x-www-form-urlencoded" => Body::Form(form(&body)?),
                "text/plain" => Body::Text,
                _ => return None,
            }
        };
        Some(Self {
            method: method.into(),
            address: address.into(),
            host: url.host_str()?.into(),
            path: url.path().into(),
            content_type: content_type.into(),
            body,
            decoded,
        })
    }

    pub fn shown(&self) -> Value {
        match &self.decoded {
            Body::Empty => Value::Null,
            Body::Form(rows) => json!({"fields":rows}),
            Body::Json(_) | Body::Text => json!({"text":self.body}),
        }
    }

    pub fn kind(&self) -> Result<Allowed, &'static str> {
        let search = match self.address.split_once('?') {
            None => String::new(),
            Some((_, raw)) => form_pattern(raw).ok_or("The search has no unambiguous pattern.")?,
        };
        let pattern = match &self.decoded {
            Body::Empty => Pattern::Empty,
            Body::Text => return Err("Plain text can only be sent once."),
            Body::Json(v) => pattern(v.clone())
                .ok_or("Only clear GraphQL queries or unambiguous JSON can be allowed.")?,
            Body::Form(_) => Pattern::Form(
                form_pattern(&self.body).ok_or("These fields have no unambiguous pattern.")?,
            ),
        };
        Ok(Allowed {
            method: self.method.clone(),
            host: self.host.clone(),
            path: self.path.clone(),
            content_type: self.content_type.clone(),
            search,
            pattern,
        })
    }

    pub fn refused_key(&self) -> Digest {
        Digest::of(
            &serde_json::to_vec(&(&self.method, &self.host, &self.path, &self.body))
                .expect("strings"),
        )
    }
}

// Check raw and decoded spellings, including escapes inside names. Decode
// percent escapes both ways since '+' means space only in a form.
pub(crate) fn spellings(text: &str) -> String {
    let mut all = text.to_string();
    for part in [
        Some(text.to_string()),
        unescape(text, false),
        unescape(&text.replace('+', "%2B"), false),
    ]
    .into_iter()
    .flatten()
    {
        all.push('\n');
        all.push_str(&part);
        let mut rest = part.as_str();
        while let Some(at) = rest.find('"') {
            rest = &rest[at..];
            let mut strings = serde_json::Deserializer::from_str(rest).into_iter::<String>();
            if let Some(Ok(plain)) = strings.next() {
                all.push('\n');
                all.push_str(&plain);
                if let Some(decoded) = unescape(&plain, false) {
                    all.push('\n');
                    all.push_str(&decoded);
                }
                rest = &rest[strings.byte_offset()..];
            } else {
                rest = &rest[1..];
            }
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn post(mime: &str, body: &str) -> Value {
        json!({"method":"POST","url":"https://app.acme.example/list?n=2&sort=up",
            "headers":{"Content-Type":mime},"hasPostData":true,"postDataEntries":[{"bytes":base64::engine::general_purpose::STANDARD.encode(body)}]})
    }

    #[test]
    fn only_whole_readable_bytes() {
        let raw = post("text/plain; charset=UTF-8", "a");
        for (key, value) in [
            ("postDataEntries", json!([])),
            ("postDataEntries", json!([{}])),
            ("postDataEntries", json!([{"bytes":"YQ=="},{}])),
            ("postDataEntries", json!([{"bytes":"//8="}])),
            ("postDataEntries", json!([{"bytes":"AA=="}])),
            ("postDataEntries", json!([{"bytes":"?"}])),
            ("postData", json!("another")),
            (
                "headers",
                json!({"content-length":"2","content-type":"text/plain"}),
            ),
            (
                "headers",
                json!({"content-type":"text/plain","Content-Type":"text/plain"}),
            ),
            (
                "headers",
                json!({"content-type":"text/plain","X-HTTP-Method-Override":"DELETE"}),
            ),
        ] {
            let mut request = raw.clone();
            request[key] = value;
            assert!(Write::read(&request).is_none(), "{request}");
        }
        for mime in [
            "multipart/form-data",
            "application/octet-stream",
            "text/plain;charset=latin1",
            "application/json",
        ] {
            assert!(Write::read(&post(mime, "x")).is_none());
        }
        assert!(Write::read(&post("text/plain", &"a".repeat(LIMIT + 1))).is_none());
        let text = Write::read(&post("text/plain", &"a".repeat(LIMIT))).unwrap();
        assert_eq!(text.body.len(), LIMIT);
        assert!(text.kind().is_err());
        let mut both = raw;
        both["postDataEntries"]
            .as_array_mut()
            .unwrap()
            .push(json!({"bytes":"Yg=="}));
        assert_eq!(Write::read(&both).unwrap().body, "ab");
    }

    #[test]
    fn the_numbers_alone_may_change() {
        let json = |s: &str| Write::read(&post("application/json", s)).and_then(|w| w.kind().ok());
        let pattern = json(r#"{"a":[1,true,"2"],"b":null}"#).unwrap();
        assert_eq!(
            json(r#"{"b":null,"a":[-2.5,true,"2"]}"#),
            Some(pattern.clone())
        );
        for other in [
            r#"{"a":[1,false,"2"],"b":null}"#,
            r#"{"a":[1,true,"3"],"b":null}"#,
            r#"{"a":[1,true,"2",3],"b":null}"#,
            r#"{"a":[1,true,"2"],"c":null}"#,
            r#"{"a":[1,true,2],"b":null}"#,
        ] {
            assert_ne!(json(other), Some(pattern.clone()));
        }
        assert!(json(r#"{"a":[{"x":2,"\u0078":3}]}"#).is_none());
        let form = |s: &str| post("application/x-www-form-urlencoded", s);
        let mut raw = form("a=2&b=keep+it");
        let request = Write::read(&raw).unwrap();
        assert_eq!(
            request.shown(),
            json!({"fields":[["a","2"],["b","keep it"]]})
        );
        let kind = request.kind().unwrap();
        raw["url"] = "https://app.acme.example/list?sort=up&n=5".into();
        raw["postDataEntries"] = form("b=keep%20it&a=42")["postDataEntries"].clone();
        let same = Write::read(&raw).unwrap();
        assert_eq!(same.kind().unwrap(), kind);
        for (key, change) in [
            ("url", "https://login.acme.example/list?n=2&sort=up"),
            ("url", "https://app.acme.example/other?n=2&sort=up"),
            ("url", "https://app.acme.example/list?n=2&sort=down"),
            ("method", "PUT"),
        ] {
            let mut miss = raw.clone();
            miss[key] = change.into();
            assert_ne!(Write::read(&miss).unwrap().kind().unwrap(), kind);
        }
        raw["headers"]["Content-Type"] = "application/x-www-form-urlencoded;charset=UTF-8".into();
        assert_ne!(Write::read(&raw).unwrap().kind().unwrap(), kind);
        for miss in [
            "a=2&b=other",
            "a=2&b=keep+it&a=4",
            "a=2&b=keep+it&%61=1",
            "a=2",
            "a=2&b=keep+it;c=4",
            "a=%zz&b=keep+it",
        ] {
            assert_ne!(
                Write::read(&form(miss)).and_then(|w| w.kind().ok()),
                Some(kind.clone())
            );
        }
    }

    #[test]
    fn only_variables_are_free_for_queries_even_without_text() {
        let kind = |v: Value| {
            Write::read(&post("application/json", &v.to_string()))
                .unwrap()
                .kind()
        };
        for mut v in [
            json!({"query":"query X { x }","n":1}),
            json!({"extensions":{"persistedQuery":{"hash":"h"}},"n":1}),
        ] {
            let k = kind(v.clone()).unwrap();
            let warned = k.words().contains("may change something");
            assert_eq!(warned, v.get("query").is_none());
            v["variables"] = json!({"x":"free"});
            assert_eq!(kind(v.clone()).unwrap(), k);
            v["n"] = json!(2);
            assert_ne!(kind(v).unwrap(), k);
        }
        assert!(kind(json!({"query":"mutation { x }"})).is_err());
        assert!(kind(json!([{"query":"mutation { x(n:1) }","variables":{"n":1}}])).is_err());
        assert!(kind(json!([{"n":1},{"extensions":{"persistedQuery":{"hash":"h"}}}])).is_err());
        for within in [
            json!({"query":"mutation($i: Int) { x(id: $i) }","variables":{"i":5}}),
            json!({"extensions":{"persistedQuery":{"hash":"h"}}}),
        ] {
            assert!(kind(json!({"ops":[within]})).is_err());
        }
        assert!(kind(json!({"filter":{"query":"shoes"},"n":1})).is_ok());
        assert!(
            kind(json!({"query":"subscription { x }","extensions":{"persistedQuery":{}}})).is_err()
        );
    }
}
