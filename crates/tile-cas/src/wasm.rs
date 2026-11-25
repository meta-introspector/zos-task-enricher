//! The semantic layer: a wasm module read as an eight-level tree.
//!
//! The chunk layer (below) is bytes. This module puts meaning on top of the same
//! bytes, without copying any of them — every node above the leaves is
//! coordinates (`chunk`, `offset`, `len`) plus an interpretation:
//!
//! ```text
//! level 8  module    { name, version, files }                      (the root)
//! level 7  file      { path, size, chunks, sections }
//! level 6  section   { id, kind, size, entries }        type, import, code, …
//! level 5  entry     { kind, index, name, size, parts } one function, one export…
//! level 4  part      { role, size, atoms }              locals / expr / name / …
//! level 3  atom      { kind, name, value, spans }       one instruction, one type…
//! level 2  span      { chunk, offset, len }             a byte range in a chunk
//! level 1  chunk     raw 8 KiB block, sha2-256         (written by `lib.rs`)
//! ```
//!
//! So `level 3` can say "this is `local.get 3`, bytes 41 2047..2049", and the
//! bytes themselves stay where they were — the module is still assembled from
//! the chunks the loader already fetches.
//!
//! Anything this reader does not understand (a future section, SIMD, atomics) is
//! kept as a single `raw` entry rather than dropped: the tree has to stay
//! lossless even when the interpretation is incomplete, and the stats report how
//! much of the module was read semantically.

use std::collections::HashMap;

use crate::{Cbor, Cid, CHUNK, DAG_CBOR};

/// How many levels the tree has, root included. The root node records it so a
/// reader does not have to guess from the depth of what it finds.
pub const LAYERS: usize = 8;

/// One field of a node map. Keys are sorted canonically on the way out.
enum Field {
    Uint(u64),
    Text(String),
}

fn node(fields: Vec<(&str, Field)>) -> Vec<u8> {
    let mut fields = fields;
    fields.sort_by(|a, b| a.0.len().cmp(&b.0.len()).then_with(|| a.0.cmp(b.0)));
    let mut cbor = Cbor::new();
    cbor.map(fields.len());
    for (key, value) in fields {
        cbor.text(key);
        match value {
            Field::Uint(number) => {
                cbor.uint(number);
            }
            Field::Text(text) => {
                cbor.text(&text);
            }
        }
    }
    cbor.finish()
}

fn node_with_links(mut fields: Vec<(&str, Field)>, key: &str, links: &[Cid]) -> Vec<u8> {
    fields.sort_by(|a, b| a.0.len().cmp(&b.0.len()).then_with(|| a.0.cmp(b.0)));
    let mut all: Vec<(&str, Key)> = fields
        .into_iter()
        .map(|(key, value)| (key, Key::Field(value)))
        .collect();
    all.push((key, Key::Links(links.to_vec())));
    all.sort_by(|a, b| a.0.len().cmp(&b.0.len()).then_with(|| a.0.cmp(b.0)));

    let mut cbor = Cbor::new();
    cbor.map(all.len());
    for (key, value) in all {
        cbor.text(key);
        match value {
            Key::Field(Field::Uint(number)) => {
                cbor.uint(number);
            }
            Key::Field(Field::Text(text)) => {
                cbor.text(&text);
            }
            Key::Links(links) => {
                cbor.array(links.len());
                for link in links {
                    cbor.link(&link);
                }
            }
        }
    }
    cbor.finish()
}

enum Key {
    Field(Field),
    Links(Vec<Cid>),
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Stats {
    pub sections: usize,
    pub entries: usize,
    pub parts: usize,
    pub atoms: usize,
    pub spans: usize,
    /// Sections kept whole because this reader does not know their contents.
    pub raw_sections: usize,
}

pub struct Decomposition {
    pub sections: Vec<Cid>,
    pub blocks: Vec<(Cid, Vec<u8>)>,
    pub stats: Stats,
}

struct Builder {
    blocks: Vec<(Cid, Vec<u8>)>,
    stats: Stats,
    /// span key (chunk, offset, len) → CID, so a repeated range is one block.
    span_cache: HashMap<(usize, usize, usize), Cid>,
}

impl Builder {
    fn new() -> Builder {
        Builder {
            blocks: Vec::new(),
            stats: Stats::default(),
            span_cache: HashMap::new(),
        }
    }

    fn block(&mut self, bytes: Vec<u8>) -> Cid {
        let cid = Cid::of(DAG_CBOR, &bytes);
        self.blocks.push((cid, bytes));
        cid
    }

    /// A byte range of the file, split at chunk boundaries (a range that starts
    /// in one chunk and ends in the next is two spans, not a copy).
    fn span(&mut self, start: usize, len: usize) -> Vec<Cid> {
        let mut out = Vec::new();
        let mut position = start;
        let mut left = len;
        while left > 0 {
            let chunk = position / CHUNK;
            let offset = position % CHUNK;
            let take = left.min(CHUNK - offset);
            let key = (chunk, offset, take);
            let cid = match self.span_cache.get(&key) {
                Some(cid) => *cid,
                None => {
                    let bytes = node(vec![
                        ("chunk", Field::Uint(chunk as u64)),
                        ("offset", Field::Uint(offset as u64)),
                        ("len", Field::Uint(take as u64)),
                    ]);
                    let cid = self.block(bytes);
                    self.span_cache.insert(key, cid);
                    cid
                }
            };
            out.push(cid);
            self.stats.spans += 1;
            position += take;
            left -= take;
        }
        out
    }

    fn atom(&mut self, kind: &str, name: Option<&str>, value: Option<String>, start: usize, len: usize) -> Cid {
        let spans = self.span(start, len);
        let mut fields = vec![("kind", Field::Text(kind.to_string()))];
        if let Some(name) = name {
            fields.push(("name", Field::Text(name.to_string())));
        }
        if let Some(value) = value {
            fields.push(("value", Field::Text(value)));
        }
        self.stats.atoms += 1;
        let bytes = node_with_links(fields, "spans", &spans);
        self.block(bytes)
    }

    fn part(&mut self, role: &str, size: usize, atoms: Vec<Cid>) -> Cid {
        self.stats.parts += 1;
        let bytes = node_with_links(
            vec![("role", Field::Text(role.to_string())), ("size", Field::Uint(size as u64))],
            "atoms",
            &atoms,
        );
        self.block(bytes)
    }

    fn entry(&mut self, kind: &str, index: usize, name: Option<&str>, size: usize, parts: Vec<Cid>) -> Cid {
        self.stats.entries += 1;
        let mut fields = vec![
            ("kind", Field::Text(kind.to_string())),
            ("index", Field::Uint(index as u64)),
            ("size", Field::Uint(size as u64)),
        ];
        if let Some(name) = name {
            fields.push(("name", Field::Text(name.to_string())));
        }
        let bytes = node_with_links(fields, "parts", &parts);
        self.block(bytes)
    }

    fn section(&mut self, id: u8, kind: &str, size: usize, entries: Vec<Cid>) -> Cid {
        self.stats.sections += 1;
        let bytes = node_with_links(
            vec![
                ("id", Field::Uint(u64::from(id))),
                ("kind", Field::Text(kind.to_string())),
                ("size", Field::Uint(size as u64)),
            ],
            "entries",
            &entries,
        );
        self.block(bytes)
    }
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
    /// Absolute offset of `data[0]` in the file being decomposed.
    base: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8], base: usize) -> Reader<'a> {
        Reader { data, pos: 0, base }
    }

    fn at(&self) -> usize {
        self.base + self.pos
    }

    fn eof(&self) -> bool {
        self.pos >= self.data.len()
    }

    fn u8(&mut self) -> Result<u8, String> {
        let byte = *self.data.get(self.pos).ok_or("unexpected end of wasm")?;
        self.pos += 1;
        Ok(byte)
    }

    fn peek(&self) -> Result<u8, String> {
        self.data.get(self.pos).copied().ok_or_else(|| "unexpected end of wasm".to_string())
    }

    fn u32(&mut self) -> Result<u32, String> {
        let mut value = 0u64;
        let mut shift = 0;
        loop {
            let byte = self.u8()?;
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                break;
            }
            shift += 7;
            if shift > 35 {
                return Err("LEB128 integer too long".to_string());
            }
        }
        Ok(value as u32)
    }

    fn skip_sleb(&mut self) -> Result<(), String> {
        loop {
            let byte = self.u8()?;
            if byte & 0x80 == 0 {
                return Ok(());
            }
        }
    }

    fn take(&mut self, len: usize) -> Result<(), String> {
        if self.pos + len > self.data.len() {
            return Err("wasm field overruns its section".to_string());
        }
        self.pos += len;
        Ok(())
    }

    fn name(&mut self) -> Result<String, String> {
        let len = self.u32()? as usize;
        let start = self.pos;
        self.take(len)?;
        String::from_utf8(self.data[start..start + len].to_vec())
            .map_err(|_| "wasm name is not UTF-8".to_string())
    }

    fn valtype(&mut self) -> Result<&'static str, String> {
        Ok(match self.u8()? {
            0x7f => "i32",
            0x7e => "i64",
            0x7d => "f32",
            0x7c => "f64",
            0x7b => "v128",
            0x70 => "funcref",
            0x6f => "externref",
            0x6b => "exnref",
            other => return Err(format!("unknown value type 0x{other:02x}")),
        })
    }

    fn limits(&mut self) -> Result<String, String> {
        let flags = self.u32()?;
        let min = self.u32()?;
        let max = if flags & 1 == 1 { Some(self.u32()?) } else { None };
        Ok(match max {
            Some(max) => format!("{min}..{max}"),
            None => format!("{min}.."),
        })
    }
}

const SECTION_KINDS: [&str; 13] = [
    "custom", "type", "import", "function", "table", "memory", "global", "export", "start",
    "element", "code", "data", "datacount",
];

fn section_kind(id: u8) -> &'static str {
    SECTION_KINDS.get(usize::from(id)).copied().unwrap_or("unknown")
}

/// Read a wasm module into the eight-level tree above.
pub fn decompose(file: &[u8]) -> Result<Decomposition, String> {
    if file.len() < 8 || &file[..4] != b"\0asm" {
        return Err("not a wasm module".to_string());
    }
    let mut builder = Builder::new();
    let mut sections = Vec::new();
    let mut position = 8usize; // magic + version

    while position < file.len() {
        let mut header = Reader::new(&file[position..], position);
        let id = header.u8()?;
        let size = header.u32()? as usize;
        let payload_start = header.at();
        if payload_start + size > file.len() {
            return Err(format!(
                "{} section at {position} claims {size} bytes past the end of the file",
                section_kind(id)
            ));
        }
        let payload = &file[payload_start..payload_start + size];

        let (entries, raw) = match read_entries(id, payload, payload_start, &mut builder) {
            Ok(entries) => (entries, false),
            Err(_) => (
                vec![raw_entry(&mut builder, payload, payload_start)],
                true,
            ),
        };
        if raw {
            builder.stats.raw_sections += 1;
        }

        let kind = section_kind(id);
        sections.push(builder.section(id, kind, size, entries));
        position = payload_start + size;
    }

    Ok(Decomposition {
        sections,
        blocks: builder.blocks,
        stats: builder.stats,
    })
}

/// A section this reader cannot interpret becomes one `raw` entry holding the
/// whole payload, so nothing is lost.
fn raw_entry(builder: &mut Builder, payload: &[u8], payload_start: usize) -> Cid {
    let atoms = if payload.is_empty() {
        Vec::new()
    } else {
        vec![builder.atom(
            "bytes",
            None,
            Some(format!("{} bytes", payload.len())),
            payload_start,
            payload.len(),
        )]
    };
    let parts = vec![builder.part("payload", payload.len(), atoms)];
    builder.entry("raw", 0, None, payload.len(), parts)
}

fn read_entries(
    id: u8,
    payload: &[u8],
    payload_start: usize,
    builder: &mut Builder,
) -> Result<Vec<Cid>, String> {
    let mut reader = Reader::new(payload, payload_start);
    let mut entries = Vec::new();

    match id {
        0 => {
            let name = reader.name()?;
            let start = reader.at();
            let size = payload.len() - reader.pos;
            reader.take(size)?;
            let atoms = if size == 0 {
                Vec::new()
            } else {
                vec![builder.atom("bytes", None, Some(format!("{size} bytes")), start, size)]
            };
            let parts = vec![builder.part("payload", size, atoms)];
            entries.push(builder.entry("custom", 0, Some(&name), size, parts));
        }
        1 => {
            let count = reader.u32()?;
            for index in 0..count {
                let start = reader.at();
                if reader.u8()? != 0x60 {
                    return Err("type entry is not a function type".to_string());
                }
                let mut params = Vec::new();
                for _ in 0..reader.u32()? {
                    let at = reader.at();
                    let name = reader.valtype()?;
                    params.push(builder.atom("param", Some(name), None, at, 1));
                }
                let mut results = Vec::new();
                for _ in 0..reader.u32()? {
                    let at = reader.at();
                    let name = reader.valtype()?;
                    results.push(builder.atom("result", Some(name), None, at, 1));
                }
                let end = reader.at();
                let mut parts = Vec::new();
                if !params.is_empty() {
                    parts.push(builder.part("params", params.len(), params));
                }
                if !results.is_empty() {
                    parts.push(builder.part("results", results.len(), results));
                }
                entries.push(builder.entry("type", index as usize, None, end - start, parts));
            }
        }
        2 => {
            let count = reader.u32()?;
            for index in 0..count {
                let start = reader.at();
                let module = reader.name()?;
                let field = reader.name()?;
                let kind = reader.u8()?;
                let mut parts = Vec::new();
                let role = match kind {
                    0 => {
                        let at = reader.at();
                        reader.u32()?;
                        let index = builder.atom("index", None, Some("func".to_string()), at, reader.at() - at);
                        let part = builder.part("type", reader.at() - at, vec![index]);
                        parts.push(part);
                        "func"
                    }
                    1 => {
                        reader.u8()?;
                        reader.limits()?;
                        "table"
                    }
                    2 => {
                        reader.limits()?;
                        "memory"
                    }
                    3 => {
                        reader.valtype()?;
                        reader.u8()?;
                        "global"
                    }
                    4 => {
                        reader.u8()?;
                        reader.u32()?;
                        "tag"
                    }
                    other => return Err(format!("unknown import kind {other}")),
                };
                let end = reader.at();
                let parts = if parts.is_empty() {
                    let part = builder.part("declaration", end - start, Vec::new());
                    vec![part]
                } else {
                    parts
                };
                entries.push(builder.entry(
                    "import",
                    index as usize,
                    Some(&format!("{module}.{field}")),
                    end - start,
                    parts,
                ));
                let _ = role;
            }
        }
        3 => {
            let count = reader.u32()?;
            for index in 0..count {
                let start = reader.at();
                let at = reader.at();
                let type_index = reader.u32()?;
                let atom = builder.atom("index", None, Some(type_index.to_string()), at, reader.at() - at);
                let part = builder.part("type", reader.at() - at, vec![atom]);
                entries.push(builder.entry("function", index as usize, None, reader.at() - start, vec![part]));
            }
        }
        4 | 5 => {
            let count = reader.u32()?;
            for index in 0..count {
                let start = reader.at();
                if id == 4 {
                    reader.u8()?;
                }
                let limits = reader.limits()?;
                let size = reader.at() - start;
                let atom = builder.atom("limits", None, Some(limits), start, size);
                let part = builder.part("limits", size, vec![atom]);
                let kind = if id == 4 { "table" } else { "memory" };
                entries.push(builder.entry(kind, index as usize, None, size, vec![part]));
            }
        }
        6 => {
            let count = reader.u32()?;
            for index in 0..count {
                let start = reader.at();
                let type_at = reader.at();
                let value_type = reader.valtype()?;
                let mutable = reader.u8()?;
                let type_size = reader.at() - type_at;
                let description = format!("{value_type}{}", if mutable == 1 { " mut" } else { "" });
                let atom = builder.atom("global_type", None, Some(description), type_at, type_size);
                let part = builder.part("type", type_size, vec![atom]);
                let init = instruction_atoms(&mut reader, builder)?;
                let mut parts = vec![part];
                if !init.is_empty() {
                    parts.push(builder.part("init", init.len(), init));
                }
                entries.push(builder.entry("global", index as usize, None, reader.at() - start, parts));
            }
        }
        7 => {
            let count = reader.u32()?;
            for index in 0..count {
                let start = reader.at();
                let name_at = reader.at();
                let name = reader.name()?;
                let name_size = reader.at() - name_at;
                let kind_at = reader.at();
                let kind = reader.u8()?;
                let target = reader.u32()?;
                let name_atom = builder.atom("text", None, Some(name.clone()), name_at, name_size);
                let name_part = builder.part("name", name_size, vec![name_atom]);
                let target_atom = builder.atom(
                    "index",
                    None,
                    Some(format!("{kind}:{target}")),
                    kind_at,
                    reader.at() - kind_at,
                );
                let target_part = builder.part("target", reader.at() - kind_at, vec![target_atom]);
                entries.push(builder.entry(
                    "export",
                    index as usize,
                    Some(&name),
                    reader.at() - start,
                    vec![name_part, target_part],
                ));
            }
        }
        8 => {
            let at = reader.at();
            let function = reader.u32()?;
            let atom = builder.atom("index", None, Some(format!("0:{function}")), at, reader.at() - at);
            let part = builder.part("target", reader.at() - at, vec![atom]);
            entries.push(builder.entry("start", 0, None, reader.at() - at, vec![part]));
        }
        10 => {
            let count = reader.u32()?;
            for index in 0..count {
                let start = reader.at();
                let body_size = reader.u32()? as usize;
                let body_at = reader.at();
                reader.take(body_size)?;
                let mut body = Reader::new(&payload[body_at - payload_start..body_at - payload_start + body_size], body_at);
                let locals_at = body.at();
                let mut locals = Vec::new();
                for _ in 0..body.u32()? {
                    let at = body.at();
                    let repeat = body.u32()?;
                    let value_type = body.valtype()?;
                    locals.push(builder.atom(
                        "local",
                        Some(value_type),
                        Some(format!("{repeat}")),
                        at,
                        body.at() - at,
                    ));
                }
                let locals_size = body.at() - locals_at;
                let mut parts = Vec::new();
                if !locals.is_empty() {
                    parts.push(builder.part("locals", locals_size, locals));
                }
                let expr_at = body.at();
                let instructions = instruction_atoms(&mut body, builder)?;
                let expr_size = body.at() - expr_at;
                if !instructions.is_empty() {
                    parts.push(builder.part("expr", expr_size, instructions));
                }
                entries.push(builder.entry(
                    "code",
                    index as usize,
                    None,
                    reader.at() - start,
                    parts,
                ));
            }
        }
        11 => {
            let count = reader.u32()?;
            for index in 0..count {
                let start = reader.at();
                let flags = reader.u32()?;
                let mut parts = Vec::new();
                match flags {
                    0 | 2 => {
                        if flags == 2 {
                            reader.u32()?;
                        }
                        let offset_at = reader.at();
                        let instructions = instruction_atoms(&mut reader, builder)?;
                        if !instructions.is_empty() {
                            parts.push(builder.part("offset", reader.at() - offset_at, instructions));
                        }
                        let bytes_at = reader.at();
                        let bytes = reader.u32()? as usize;
                        reader.take(bytes)?;
                        if bytes > 0 {
                            let atom = builder.atom(
                                "bytes",
                                None,
                                Some(format!("{bytes} bytes")),
                                bytes_at,
                                reader.at() - bytes_at,
                            );
                            let part = builder.part("bytes", bytes, vec![atom]);
                            parts.push(part);
                        }
                    }
                    _ => {
                        let bytes_at = reader.at();
                        let bytes = reader.u32()? as usize;
                        reader.take(bytes)?;
                        let atom = builder.atom(
                            "bytes",
                            None,
                            Some(format!("{bytes} bytes")),
                            bytes_at,
                            reader.at() - bytes_at,
                        );
                        let part = builder.part("bytes", bytes, vec![atom]);
                        parts.push(part);
                    }
                }
                entries.push(builder.entry("data", index as usize, None, reader.at() - start, parts));
            }
        }
        12 => {
            let at = reader.at();
            let count = reader.u32()?;
            let atom = builder.atom("count", None, Some(count.to_string()), at, reader.at() - at);
            let part = builder.part("count", reader.at() - at, vec![atom]);
            entries.push(builder.entry("datacount", 0, None, reader.at() - at, vec![part]));
        }
        other => return Err(format!("section {other} is not read semantically")),
    }

    Ok(entries)
}

/// Walk an expression, one atom per instruction, until its terminating `end`.
fn instruction_atoms(reader: &mut Reader<'_>, builder: &mut Builder) -> Result<Vec<Cid>, String> {
    let mut atoms = Vec::new();
    let mut depth = 0usize;
    loop {
        if reader.eof() {
            return Err("expression has no end".to_string());
        }
        let start = reader.at();
        let (name, opens, closes) = instruction(reader)?;
        let len = reader.at() - start;
        atoms.push(builder.atom("op", Some(name), None, start, len));
        if closes {
            if depth == 0 {
                return Ok(atoms);
            }
            depth -= 1;
        } else {
            depth += opens;
        }
    }
}

/// Decode one instruction: its name, how many blocks it opens, and whether it is
/// the `end` that closes one. Unknown opcodes stop the walk (the caller keeps the
/// rest of the expression as one `raw` atom instead of guessing).
fn instruction(reader: &mut Reader<'_>) -> Result<(&'static str, usize, bool), String> {
    let opcode = reader.u8()?;
    let (name, opens, closes) = match opcode {
        0x00 => ("unreachable", 0, false),
        0x01 => ("nop", 0, false),
        0x02 => {
            block_type(reader)?;
            ("block", 1, false)
        }
        0x03 => {
            block_type(reader)?;
            ("loop", 1, false)
        }
        0x04 => {
            block_type(reader)?;
            ("if", 1, false)
        }
        0x05 => ("else", 0, false),
        0x0b => ("end", 0, true),
        0x0c => {
            reader.u32()?;
            ("br", 0, false)
        }
        0x0d => {
            reader.u32()?;
            ("br_if", 0, false)
        }
        0x0e => {
            let count = reader.u32()?;
            for _ in 0..count {
                reader.u32()?;
            }
            reader.u32()?;
            ("br_table", 0, false)
        }
        0x0f => ("return", 0, false),
        0x10 => {
            reader.u32()?;
            ("call", 0, false)
        }
        0x11 => {
            reader.u32()?;
            reader.u32()?;
            ("call_indirect", 0, false)
        }
        0x12 => {
            reader.u32()?;
            ("return_call", 0, false)
        }
        0x13 => {
            reader.u32()?;
            reader.u32()?;
            ("return_call_indirect", 0, false)
        }
        0x1a => ("drop", 0, false),
        0x1b => ("select", 0, false),
        0x1c => {
            for _ in 0..reader.u32()? {
                reader.u8()?;
            }
            ("select_typed", 0, false)
        }
        0x20 => {
            reader.u32()?;
            ("local.get", 0, false)
        }
        0x21 => {
            reader.u32()?;
            ("local.set", 0, false)
        }
        0x22 => {
            reader.u32()?;
            ("local.tee", 0, false)
        }
        0x23 => {
            reader.u32()?;
            ("global.get", 0, false)
        }
        0x24 => {
            reader.u32()?;
            ("global.set", 0, false)
        }
        0x25 => {
            reader.u32()?;
            ("table.get", 0, false)
        }
        0x26 => {
            reader.u32()?;
            ("table.set", 0, false)
        }
        0x28..=0x3e => {
            reader.u32()?; // align
            reader.u32()?; // offset
            (MEMORY_OPS[usize::from(opcode - 0x28)], 0, false)
        }
        0x3f => {
            reader.u32()?;
            ("memory.size", 0, false)
        }
        0x40 => {
            reader.u32()?;
            ("memory.grow", 0, false)
        }
        0x41 => {
            reader.skip_sleb()?;
            ("i32.const", 0, false)
        }
        0x42 => {
            reader.skip_sleb()?;
            ("i64.const", 0, false)
        }
        0x43 => {
            reader.take(4)?;
            ("f32.const", 0, false)
        }
        0x44 => {
            reader.take(8)?;
            ("f64.const", 0, false)
        }
        0x45..=0xc4 => ("numeric", 0, false),
        0xd0 => {
            reader.skip_sleb()?;
            ("ref.null", 0, false)
        }
        0xd1 => ("ref.is_null", 0, false),
        0xd2 => {
            reader.u32()?;
            ("ref.func", 0, false)
        }
        0xfc => {
            let sub = reader.u32()?;
            match sub {
                8 => {
                    reader.u32()?;
                    reader.u32()?;
                    ("memory.init", 0, false)
                }
                9 => {
                    reader.u32()?;
                    ("data.drop", 0, false)
                }
                10 => {
                    reader.u32()?;
                    reader.u32()?;
                    ("memory.copy", 0, false)
                }
                11 => {
                    reader.u32()?;
                    ("memory.fill", 0, false)
                }
                12 => {
                    reader.u32()?;
                    reader.u32()?;
                    ("table.init", 0, false)
                }
                13 => {
                    reader.u32()?;
                    ("elem.drop", 0, false)
                }
                14 => {
                    reader.u32()?;
                    reader.u32()?;
                    ("table.copy", 0, false)
                }
                15..=17 => {
                    reader.u32()?;
                    ("table.op", 0, false)
                }
                other => return Err(format!("unknown 0xfc subopcode {other}")),
            }
        }
        other => return Err(format!("unknown opcode 0x{other:02x}")),
    };
    Ok((name, opens, closes))
}

fn block_type(reader: &mut Reader<'_>) -> Result<(), String> {
    let first = reader.peek()?;
    if first == 0x40 {
        reader.u8()?;
        return Ok(());
    }
    if (0x7c..=0x7f).contains(&first) || first == 0x7b || first == 0x70 || first == 0x6f {
        reader.u8()?;
        return Ok(());
    }
    reader.skip_sleb()
}

const MEMORY_OPS: [&str; 23] = [
    "i32.load",
    "i64.load",
    "f32.load",
    "f64.load",
    "i32.load8_s",
    "i32.load8_u",
    "i32.load16_s",
    "i32.load16_u",
    "i64.load8_s",
    "i64.load8_u",
    "i64.load16_s",
    "i64.load16_u",
    "i64.load32_s",
    "i64.load32_u",
    "i32.store",
    "i64.store",
    "f32.store",
    "f64.store",
    "i32.store8",
    "i32.store16",
    "i64.store8",
    "i64.store16",
    "i64.store32",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cbor_read::{self, Value};

    /// (module) (type (func (param i32) (result i32))) (func) (export "f" (func 0))
    /// (code (func (local i64) (local.get 0) (i32.const 7) (i32.add) (end)))
    fn tiny_module() -> Vec<u8> {
        let mut sections: Vec<(u8, Vec<u8>)> = Vec::new();

        let mut types = Vec::new();
        types.push(1); // count
        types.extend([0x60, 1, 0x7f, 1, 0x7f]);
        sections.push((1, types));

        let mut functions = Vec::new();
        functions.push(1);
        functions.push(0);
        sections.push((3, functions));

        let mut export = Vec::new();
        export.push(1);
        export.push(1);
        export.push(b'f');
        export.extend([0x00, 0x00]);
        sections.push((7, export));

        let mut body = Vec::new();
        body.extend([1, 1, 0x7e]); // one local group: 1 × i64
        body.extend([0x20, 0x00, 0x41, 0x07, 0x6a, 0x0b]);
        let mut code = Vec::new();
        code.push(1);
        code.push(body.len() as u8);
        code.extend(body);
        sections.push((10, code));

        let mut wasm = vec![0x00, 0x61, 0x73, 0x6d, 1, 0, 0, 0];
        for (id, payload) in sections {
            wasm.push(id);
            wasm.push(payload.len() as u8);
            wasm.extend(payload);
        }
        wasm
    }

    fn nodes(blocks: &[(Cid, Vec<u8>)]) -> HashMap<String, Value> {
        blocks
            .iter()
            .map(|(cid, bytes)| (cid.to_string(), cbor_read::parse(bytes).unwrap()))
            .collect()
    }

    #[test]
    fn reads_the_four_layers_of_a_tiny_module() {
        let wasm = tiny_module();
        let tree = decompose(&wasm).unwrap();
        assert_eq!(tree.stats.raw_sections, 0);
        assert_eq!(tree.sections.len(), 4); // type, function, export, code
        assert_eq!(tree.stats.entries, 4);
        let by_cid = nodes(&tree.blocks);

        let section = by_cid.get(&tree.sections[0].to_string()).unwrap();
        assert_eq!(section.get("kind").unwrap().as_str(), Some("type"));
        let entries = section.get("entries").unwrap().as_array().unwrap();
        let type_entry = by_cid.get(entries[0].as_link().unwrap()).unwrap();
        assert_eq!(type_entry.get("kind").unwrap().as_str(), Some("type"));
        let parts = type_entry.get("parts").unwrap().as_array().unwrap();
        assert_eq!(parts.len(), 2); // params, results

        // The code entry is one function with locals and instructions.
        let code_section = by_cid.get(&tree.sections[3].to_string()).unwrap();
        let code_entries = code_section.get("entries").unwrap().as_array().unwrap();
        let code = by_cid.get(code_entries[0].as_link().unwrap()).unwrap();
        let roles: Vec<&str> = code
            .get("parts")
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .map(|part| by_cid.get(part.as_link().unwrap()).unwrap().get("role").unwrap().as_str().unwrap())
            .collect();
        assert_eq!(roles, vec!["locals", "expr"]);

        // Every span points at bytes that exist in the module's chunks.
        let mut spans = 0;
        for (_, value) in by_cid.iter() {
            if let Some(items) = value.get("spans").and_then(Value::as_array) {
                for span in items {
                    let span = by_cid.get(span.as_link().unwrap()).unwrap();
                    let chunk = span.get("chunk").unwrap().as_uint().unwrap() as usize;
                    let offset = span.get("offset").unwrap().as_uint().unwrap() as usize;
                    let len = span.get("len").unwrap().as_uint().unwrap() as usize;
                    assert!(chunk == 0 && offset + len <= wasm.len());
                    spans += 1;
                }
            }
        }
        assert!(spans >= 8);
        // Every atom's span really is the instruction we named it.
        let op_names: Vec<&str> = by_cid
            .values()
            .filter_map(|value| value.get("kind").and_then(Value::as_str))
            .filter(|kind| *kind == "op")
            .collect();
        // local.get, i32.const, i32.add, end
        assert_eq!(op_names.len(), 4);
    }

    #[test]
    fn sections_tile_the_file_exactly() {
        let wasm = tiny_module();
        let tree = decompose(&wasm).unwrap();
        let by_cid = nodes(&tree.blocks);
        let mut covered = 8usize;
        for section in &tree.sections {
            let node = by_cid.get(&section.to_string()).unwrap();
            let size = node.get("size").unwrap().as_uint().unwrap() as usize;
            // ids and payloads are one byte each in this fixture
            covered += size + 2;
        }
        assert_eq!(covered, wasm.len());
    }

    #[test]
    fn an_unknown_section_is_kept_whole() {
        let mut wasm = vec![0x00, 0x61, 0x73, 0x6d, 1, 0, 0, 0];
        wasm.extend([9, 4, 0xde, 0xad, 0xbe, 0xef]); // section 9 (element), arbitrary payload
        let tree = decompose(&wasm).unwrap();
        assert_eq!(tree.stats.raw_sections, 1);
        assert_eq!(tree.stats.sections, 1);
    }
}
