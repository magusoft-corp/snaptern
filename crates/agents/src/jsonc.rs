//! A small editor for JSON files that may contain comments and trailing commas (JSONC, as
//! used by VS Code, Zed, Gemini CLI and opencode).
//!
//! It finds the byte span of every value, so one entry can be added, replaced or removed
//! while every other byte of the file — comments, key order, indentation — stays as it was.
//! A plain `serde_json` round trip would reorder keys and drop comments.

use serde_json::Value;

#[derive(Debug)]
struct Node {
    start: usize,
    end: usize,
    kind: Kind,
}

#[derive(Debug)]
enum Kind {
    Object(Vec<Item>),
    Array(Vec<Item>),
    Scalar,
}

/// An object member (with `key`) or an array element; `start` is where the key or the
/// element begins.
#[derive(Debug)]
struct Item {
    key: Option<String>,
    start: usize,
    value: Node,
}

impl Node {
    fn items(&self) -> &[Item] {
        match &self.kind {
            Kind::Object(items) | Kind::Array(items) => items,
            Kind::Scalar => &[],
        }
    }

    fn member(&self, key: &str) -> Option<&Item> {
        match &self.kind {
            Kind::Object(items) => items.iter().rev().find(|i| i.key.as_deref() == Some(key)),
            _ => None,
        }
    }
}

/// Where the entry lives inside the container at the end of the path.
#[derive(Clone, Copy, Debug)]
pub enum Slot<'a> {
    /// `"key": entry` in an object.
    Key(&'a str),
    /// An object element of an array whose `field` is `id`.
    ArrayId { field: &'a str, id: &'a str },
}

struct Parser<'a> {
    text: &'a str,
    b: &'a [u8],
    i: usize,
}

impl Parser<'_> {
    fn error(&self, what: &str) -> String {
        let line = self.text[..self.i.min(self.text.len())]
            .matches('\n')
            .count()
            + 1;
        format!("{what} on line {line}")
    }

    fn skip_ws(&mut self) -> Result<(), String> {
        loop {
            match self.b.get(self.i) {
                Some(b' ' | b'\t' | b'\n' | b'\r') => self.i += 1,
                Some(b'/') if self.b.get(self.i + 1) == Some(&b'/') => {
                    while self.i < self.b.len() && self.b[self.i] != b'\n' {
                        self.i += 1;
                    }
                }
                Some(b'/') if self.b.get(self.i + 1) == Some(&b'*') => {
                    match self.text[self.i + 2..].find("*/") {
                        Some(end) => self.i += 2 + end + 2,
                        None => return Err(self.error("unterminated comment")),
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    fn value(&mut self) -> Result<Node, String> {
        self.skip_ws()?;
        let start = self.i;
        let kind = match self.b.get(self.i) {
            Some(b'{') => Kind::Object(self.items(b'}', true)?),
            Some(b'[') => Kind::Array(self.items(b']', false)?),
            Some(b'"') => {
                self.string()?;
                Kind::Scalar
            }
            Some(_) => {
                while let Some(c) = self.b.get(self.i) {
                    if matches!(c, b',' | b']' | b'}' | b' ' | b'\t' | b'\n' | b'\r' | b'/') {
                        break;
                    }
                    self.i += 1;
                }
                if self.i == start {
                    return Err(self.error("unexpected character"));
                }
                Kind::Scalar
            }
            None => return Err(self.error("unexpected end of file")),
        };
        Ok(Node {
            start,
            end: self.i,
            kind,
        })
    }

    fn items(&mut self, close: u8, keyed: bool) -> Result<Vec<Item>, String> {
        self.i += 1;
        let mut items = Vec::new();
        loop {
            self.skip_ws()?;
            if self.b.get(self.i) == Some(&close) {
                self.i += 1;
                return Ok(items);
            }
            let start = self.i;
            let key = if keyed {
                if self.b.get(self.i) != Some(&b'"') {
                    return Err(self.error("expected a quoted key"));
                }
                let key = self.string()?;
                self.skip_ws()?;
                if self.b.get(self.i) != Some(&b':') {
                    return Err(self.error("expected ':'"));
                }
                self.i += 1;
                Some(key)
            } else {
                None
            };
            let value = self.value()?;
            items.push(Item { key, start, value });
            self.skip_ws()?;
            match self.b.get(self.i) {
                Some(b',') => self.i += 1,
                Some(c) if *c == close => {}
                _ => return Err(self.error("expected ',' or a closing bracket")),
            }
        }
    }

    fn string(&mut self) -> Result<String, String> {
        let start = self.i;
        self.i += 1;
        loop {
            match self.b.get(self.i) {
                Some(b'\\') => self.i += 2,
                Some(b'"') => {
                    self.i += 1;
                    break;
                }
                Some(_) => self.i += 1,
                None => return Err(self.error("unterminated string")),
            }
        }
        serde_json::from_str(&self.text[start..self.i]).map_err(|e| self.error(&e.to_string()))
    }
}

/// `text` without comments and trailing commas: plain JSON for `serde_json`.
fn strict(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut copied = 0;
    while i < b.len() {
        match b[i] {
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                out.push_str(&text[copied..i]);
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                copied = i;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                out.push_str(&text[copied..i]);
                i = text[i + 2..].find("*/").map_or(b.len(), |e| i + 2 + e + 2);
                out.push(' ');
                copied = i;
            }
            b',' => {
                // Drop the comma when only whitespace and comments precede `}` or `]`.
                let mut p = Parser { text, b, i: i + 1 };
                if p.skip_ws().is_ok() && matches!(b.get(p.i), Some(b'}' | b']')) {
                    out.push_str(&text[copied..i]);
                    copied = i + 1;
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    out.push_str(&text[copied.min(text.len())..]);
    out
}

fn parse(text: &str) -> Result<Node, String> {
    // Validate with serde_json first: its messages are precise and it checks scalars.
    let bom = if text.starts_with('\u{feff}') { 3 } else { 0 };
    serde_json::from_str::<Value>(&strict(&text[bom..])).map_err(|e| e.to_string())?;
    let mut p = Parser {
        text,
        b: text.as_bytes(),
        i: bom,
    };
    let root = p.value()?;
    p.skip_ws()?;
    if p.i != text.len() {
        return Err(p.error("unexpected text after the end"));
    }
    if !matches!(root.kind, Kind::Object(_)) {
        return Err("the file does not contain a JSON object".into());
    }
    Ok(root)
}

enum Found<'n> {
    Entry(&'n Item),
    /// No entry: `container` is the deepest existing node on the path, and the last
    /// `missing` path segments below it still have to be created.
    Missing {
        container: &'n Node,
        missing: usize,
    },
}

fn locate<'n>(text: &str, root: &'n Node, path: &[&str], slot: Slot) -> Result<Found<'n>, String> {
    if path.is_empty() && matches!(slot, Slot::ArrayId { .. }) {
        return Err("an array slot needs a path".into());
    }
    let mut node = root;
    for (depth, seg) in path.iter().enumerate() {
        let Some(item) = node.member(seg) else {
            return Ok(Found::Missing {
                container: node,
                missing: path.len() - depth,
            });
        };
        node = &item.value;
        let last = depth + 1 == path.len();
        let ok = match (&node.kind, slot) {
            (Kind::Array(_), Slot::ArrayId { .. }) => last,
            (Kind::Object(_), Slot::ArrayId { .. }) => !last,
            (Kind::Object(_), Slot::Key(_)) => true,
            _ => false,
        };
        if !ok {
            return Err(format!("\"{seg}\" is not the expected kind of value"));
        }
    }
    let found = match slot {
        Slot::Key(key) => node.member(key),
        Slot::ArrayId { field, id } => node.items().iter().find(|item| {
            item.value.member(field).is_some_and(|f| {
                serde_json::from_str::<String>(&text[f.value.start..f.value.end])
                    .is_ok_and(|s| s == id)
            })
        }),
    };
    Ok(match found {
        Some(item) => Found::Entry(item),
        None => Found::Missing {
            container: node,
            missing: 0,
        },
    })
}

/// An object's members in file order (`serde_json::Map` would sort them).
pub type Fields = Vec<(String, Value)>;

/// A value to write; objects keep the given key order.
#[derive(Clone, Debug)]
pub enum Out {
    Value(Value),
    Object(Vec<(String, Out)>),
    Array(Vec<Out>),
}

impl From<&Fields> for Out {
    fn from(fields: &Fields) -> Self {
        Out::Object(
            fields
                .iter()
                .map(|(k, v)| (k.clone(), Out::Value(v.clone())))
                .collect(),
        )
    }
}

/// The members of the entry at `path` / `slot`, or `None`. An empty text counts as `{}`.
pub fn get(text: &str, path: &[&str], slot: Slot) -> Result<Option<Fields>, String> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    let root = parse(text)?;
    let Found::Entry(item) = locate(text, &root, path, slot)? else {
        return Ok(None);
    };
    let Kind::Object(members) = &item.value.kind else {
        return Err("the Snaptern entry is not an object".into());
    };
    members
        .iter()
        .map(|m| {
            let raw = strict(&text[m.value.start..m.value.end]);
            let value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
            Ok((m.key.clone().unwrap_or_default(), value))
        })
        .collect::<Result<Fields, String>>()
        .map(Some)
}

/// `text` with the entry at `path` / `slot` set to `value` (missing parents are created).
pub fn set(text: &str, path: &[&str], slot: Slot, value: &Out) -> Result<String, String> {
    if text.trim().is_empty() {
        let out = set("{}", path, slot, value)?;
        return Ok(out + "\n");
    }
    let root = parse(text)?;
    let unit = indent_unit(text);
    match locate(text, &root, path, slot)? {
        Found::Entry(item) => {
            let indent = line_indent(text, item.start);
            let rendered = render(value, &unit, &indent);
            Ok(splice(text, item.value.start, item.value.end, &rendered))
        }
        Found::Missing { container, missing } => {
            let mut value = value.clone();
            let mut key = match slot {
                Slot::Key(key) => Some(key),
                Slot::ArrayId { .. } => None,
            };
            if missing > 0 {
                // Wrap from the innermost missing segment outwards.
                value = match key {
                    Some(k) => Out::Object(vec![(k.to_string(), value)]),
                    None => Out::Array(vec![value]),
                };
                let segs = &path[path.len() - missing..];
                for seg in segs[1..].iter().rev() {
                    value = Out::Object(vec![(seg.to_string(), value)]);
                }
                key = Some(segs[0]);
            }
            Ok(insert(text, container, key, &value, &unit))
        }
    }
}

/// `text` without the entry at `path` / `slot`, or `None` when there is no such entry.
pub fn remove(text: &str, path: &[&str], slot: Slot) -> Result<Option<String>, String> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    let root = parse(text)?;
    let Found::Entry(entry) = locate(text, &root, path, slot)? else {
        return Ok(None);
    };
    let mut container = &root;
    for seg in path {
        container = &container.member(seg).expect("located above").value;
    }
    let items = container.items();
    let idx = items
        .iter()
        .position(|i| std::ptr::eq(i, entry))
        .expect("the entry is in its container");
    let out = if items.len() == 1 {
        let close = container.end - 1;
        let mut end = entry.value.end;
        if let Some(comma) = comma_after(text, end) {
            end = comma + 1;
        }
        let rest = format!(
            "{}{}",
            &text[container.start + 1..entry.start],
            &text[end..close]
        );
        if rest.trim().is_empty() {
            splice(text, container.start + 1, close, "")
        } else {
            splice(text, entry.start, end, "")
        }
    } else if idx == 0 {
        splice(text, entry.start, items[1].start, "")
    } else {
        splice(text, items[idx - 1].value.end, entry.value.end, "")
    };
    Ok(Some(out))
}

/// Position of a `,` that follows `pos` after only whitespace and comments.
fn comma_after(text: &str, pos: usize) -> Option<usize> {
    let mut p = Parser {
        text,
        b: text.as_bytes(),
        i: pos,
    };
    (p.skip_ws().is_ok() && text.as_bytes().get(p.i) == Some(&b',')).then_some(p.i)
}

fn splice(text: &str, start: usize, end: usize, with: &str) -> String {
    let mut out = String::with_capacity(text.len() + with.len());
    out.push_str(&text[..start]);
    out.push_str(with);
    out.push_str(&text[end..]);
    out
}

/// Leading whitespace of the line containing `pos`.
fn line_indent(text: &str, pos: usize) -> String {
    let start = text[..pos].rfind('\n').map_or(0, |i| i + 1);
    text[start..]
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect()
}

/// The indentation step of the file: the leading whitespace of its first indented line.
fn indent_unit(text: &str) -> String {
    text.lines()
        .map(|l| {
            l.chars()
                .take_while(|c| *c == ' ' || *c == '\t')
                .collect::<String>()
        })
        .find(|ws| !ws.is_empty())
        .unwrap_or_else(|| "  ".into())
}

/// Pretty JSON indented by `unit`, continuation lines prefixed with `base`.
fn render(value: &Out, unit: &str, base: &str) -> String {
    let inner = format!("{base}{unit}");
    match value {
        Out::Value(v) => pretty(v, unit).replace('\n', &format!("\n{base}")),
        Out::Object(fields) if fields.is_empty() => "{}".into(),
        Out::Array(items) if items.is_empty() => "[]".into(),
        Out::Object(fields) => {
            let body: Vec<String> = fields
                .iter()
                .map(|(k, v)| format!("{inner}{}: {}", quote(k), render(v, unit, &inner)))
                .collect();
            format!("{{\n{}\n{base}}}", body.join(",\n"))
        }
        Out::Array(items) => {
            let body: Vec<String> = items
                .iter()
                .map(|v| format!("{inner}{}", render(v, unit, &inner)))
                .collect();
            format!("[\n{}\n{base}]", body.join(",\n"))
        }
    }
}

/// One-line JSON (`{"a": 1, "b": [2]}`).
fn compact(value: &Out) -> String {
    match value {
        Out::Value(v) => v.to_string(),
        Out::Object(fields) => {
            let body: Vec<String> = fields
                .iter()
                .map(|(k, v)| format!("{}: {}", quote(k), compact(v)))
                .collect();
            format!("{{{}}}", body.join(", "))
        }
        Out::Array(items) => {
            let body: Vec<String> = items.iter().map(compact).collect();
            format!("[{}]", body.join(", "))
        }
    }
}

fn pretty(value: &Value, unit: &str) -> String {
    use serde::Serialize;
    let mut out = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(unit.as_bytes());
    let mut ser = serde_json::Serializer::with_formatter(&mut out, formatter);
    value
        .serialize(&mut ser)
        .expect("JSON values always serialize");
    String::from_utf8(out).expect("serde_json writes UTF-8")
}

fn quote(key: &str) -> String {
    Value::String(key.into()).to_string()
}

fn insert(text: &str, container: &Node, key: Option<&str>, value: &Out, unit: &str) -> String {
    let item = |indent: &str| {
        let value = render(value, unit, indent);
        match key {
            Some(k) => format!("{}: {value}", quote(k)),
            None => value,
        }
    };
    let close = container.end - 1;
    // Start of the whitespace before the closing bracket.
    let tail = text[..close]
        .trim_end_matches([' ', '\t', '\r', '\n'])
        .len();
    let items = container.items();
    let Some(last) = items.last() else {
        let outer = line_indent(text, container.start);
        let indent = format!("{outer}{unit}");
        return if tail == container.start + 1 {
            splice(
                text,
                tail,
                close,
                &format!("\n{indent}{}\n{outer}", item(&indent)),
            )
        } else {
            splice(text, tail, tail, &format!("\n{indent}{}", item(&indent)))
        };
    };
    let has_comma = comma_after(text, last.value.end).is_some();
    if !text[container.start..container.end].contains('\n') {
        let one_line = match key {
            Some(k) => format!("{}: {}", quote(k), compact(value)),
            None => compact(value),
        };
        return if has_comma {
            splice(text, tail, tail, &format!(" {one_line}"))
        } else {
            splice(
                text,
                last.value.end,
                last.value.end,
                &format!(", {one_line}"),
            )
        };
    }
    let first = &items[0];
    let indent = if text[..first.start]
        .trim_end_matches([' ', '\t'])
        .ends_with('\n')
    {
        line_indent(text, first.start)
    } else {
        format!("{}{unit}", line_indent(text, container.start))
    };
    let out = splice(text, tail, tail, &format!("\n{indent}{}", item(&indent)));
    if has_comma {
        out
    } else {
        splice(&out, last.value.end, last.value.end, ",")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SERVERS: &[&str] = &["mcpServers"];
    const SNAP: Slot = Slot::Key("snaptern");

    fn fields(pairs: &[(&str, Value)]) -> Fields {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
    }

    fn entry() -> Fields {
        fields(&[
            ("command", json!("/opt/snaptern/snaptern-mcp")),
            ("args", json!([])),
        ])
    }

    fn out(f: &Fields) -> Out {
        Out::from(f)
    }

    #[test]
    fn adds_to_an_empty_file() {
        let text = set("", SERVERS, SNAP, &out(&entry())).unwrap();
        assert_eq!(
            text,
            "{\n  \"mcpServers\": {\n    \"snaptern\": {\n      \"command\": \"/opt/snaptern/snaptern-mcp\",\n      \"args\": []\n    }\n  }\n}\n"
        );
        assert_eq!(get(&text, SERVERS, SNAP).unwrap(), Some(entry()));
    }

    #[test]
    fn keeps_comments_order_and_tabs() {
        let text = "// my settings\n{\n\t\"theme\": \"dark\", // nice\n\t\"mcpServers\": {\n\t\t\"other\": { \"command\": \"x\" }\n\t},\n\t\"z\": 1,\n}\n";
        let new = set(text, SERVERS, SNAP, &out(&entry())).unwrap();
        assert!(new.starts_with("// my settings\n{\n\t\"theme\": \"dark\", // nice\n"));
        assert!(new.contains(
            "\t\t\"other\": { \"command\": \"x\" },\n\t\t\"snaptern\": {\n\t\t\t\"command\""
        ));
        assert!(new.ends_with("\t\"z\": 1,\n}\n"));
        assert_eq!(get(&new, SERVERS, SNAP).unwrap(), Some(entry()));
        assert_eq!(
            get(&new, SERVERS, Slot::Key("other")).unwrap(),
            Some(fields(&[("command", json!("x"))]))
        );
        assert_eq!(remove(&new, SERVERS, SNAP).unwrap().unwrap(), text);
    }

    #[test]
    fn creates_missing_parent_and_removes_it_back_to_empty() {
        let text = "{\n  \"a\": 1\n}";
        let new = set(text, SERVERS, SNAP, &out(&entry())).unwrap();
        assert!(new.contains("\"a\": 1,\n  \"mcpServers\": {\n    \"snaptern\""));
        let removed = remove(&new, SERVERS, SNAP).unwrap().unwrap();
        assert_eq!(removed, "{\n  \"a\": 1,\n  \"mcpServers\": {}\n}");
    }

    #[test]
    fn replaces_an_existing_entry_in_place() {
        let text = "{\"mcpServers\": {\"snaptern\": {\"command\": \"old\"}, \"b\": {}}}";
        let new_entry = fields(&[("command", json!("new"))]);
        let new = set(text, SERVERS, SNAP, &out(&new_entry)).unwrap();
        assert!(new.starts_with("{\"mcpServers\": {\"snaptern\": {\n"));
        assert_eq!(get(&new, SERVERS, SNAP).unwrap(), Some(new_entry));
        let removed = remove(&new, SERVERS, SNAP).unwrap().unwrap();
        assert_eq!(removed, "{\"mcpServers\": {\"b\": {}}}");
    }

    #[test]
    fn single_line_objects_stay_on_one_line() {
        let text = "{\"mcpServers\": {\"x\": true}}";
        let new = set(text, SERVERS, SNAP, &out(&entry())).unwrap();
        assert_eq!(
            new,
            "{\"mcpServers\": {\"x\": true, \"snaptern\": {\"command\": \"/opt/snaptern/snaptern-mcp\", \"args\": []}}}"
        );
        assert_eq!(remove(&new, SERVERS, SNAP).unwrap().unwrap(), text);
    }

    #[test]
    fn array_slots_match_by_id() {
        let slot = Slot::ArrayId {
            field: "id",
            id: "snaptern",
        };
        let path = &["mcp", "servers"];
        let e = fields(&[("id", json!("snaptern")), ("command", json!("a"))]);
        let new = set("{}", path, slot, &out(&e)).unwrap();
        assert_eq!(get(&new, path, slot).unwrap(), Some(e));
        let text = "{\n  \"mcp\": {\n    \"servers\": [\n      {\"id\": \"other\"}\n    ]\n  }\n}";
        let new = set(
            text,
            path,
            slot,
            &out(&fields(&[("id", json!("snaptern"))])),
        )
        .unwrap();
        assert!(new.contains(
            "{\"id\": \"other\"},\n      {\n        \"id\": \"snaptern\"\n      }\n    ]"
        ));
        let e2 = fields(&[("id", json!("snaptern")), ("x", json!(1))]);
        let new2 = set(&new, path, slot, &out(&e2)).unwrap();
        assert_eq!(new2.matches("snaptern").count(), 1);
        assert_eq!(remove(&new2, path, slot).unwrap().unwrap(), text);
    }

    #[test]
    fn rejects_malformed_files_and_wrong_types() {
        let e = out(&entry());
        assert!(set("{\"a\": }", SERVERS, SNAP, &e).is_err());
        assert!(set("{ /* open", SERVERS, SNAP, &e).is_err());
        assert!(set("[1, 2]", SERVERS, SNAP, &e).is_err());
        assert!(set("{\"mcpServers\": []}", SERVERS, SNAP, &e).is_err());
        assert!(set("{\"a\": 1} trailing", SERVERS, SNAP, &e).is_err());
        assert!(get("{\"mcpServers\": {\"snaptern\": 3}}", SERVERS, SNAP).is_err());
        assert!(set("{\"a\": 1,} // ok", SERVERS, SNAP, &e).is_ok());
    }

    #[test]
    fn comment_markers_inside_strings_are_text() {
        let text = "{\"url\": \"http://x/*y*/\", \"s\": \"a,}\", \"mcpServers\": {}}";
        let new = set(text, SERVERS, SNAP, &out(&entry())).unwrap();
        assert!(
            new.starts_with("{\"url\": \"http://x/*y*/\", \"s\": \"a,}\", \"mcpServers\": {\n")
        );
        assert_eq!(get(&new, SERVERS, SNAP).unwrap(), Some(entry()));
    }

    #[test]
    fn keeps_a_byte_order_mark() {
        let new = set("\u{feff}{}", SERVERS, SNAP, &out(&entry())).unwrap();
        assert!(new.starts_with('\u{feff}'));
        assert!(get(&new, SERVERS, SNAP).unwrap().is_some());
    }
}
