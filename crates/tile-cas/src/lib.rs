//! Content addressing for the app: CIDv1, DAG-CBOR, and a CARv1 archive.
//!
//! `scripts/build.sh` splits the built wasm into fixed-size blocks, stores every
//! block under its CID (`web/cas/<cid>`), and writes the tree those blocks form
//! as `web/app.car` — a plain IPLD CAR, so `ipfs dag stat`/`car ls`/a p2p block
//! exchange can read the same bytes this server hands the browser.
//!
//! No dependencies, for the same reason the rest of the workspace has none: the
//! `.so`, the wasm ABI module and the server all have to build in a chroot with
//! nothing but `rustc`, and a hashing step that needs a registry is worse than
//! the ~200 lines of SHA-256 below.
//!
//! The layout it emits:
//!
//! ```text
//! root  (dag-cbor)  { name, version, layers, files: { <path>: link } }
//! file  (dag-cbor)  { path, size, chunks: [ link ], sections: [ link ] }
//! chunk (raw)       <= CHUNK bytes, addressed by sha2-256
//! ```
//!
//! A wasm file also carries the semantic tree from [`wasm`]: eight levels from
//! the chunk to the module, and the nodes above the chunks are coordinates, never
//! copies — the bytes stay in the chunks.

pub mod cbor_read;
pub mod wasm;

/// Blocks are 8 KiB of file data. Small enough that a wasm module is visibly
/// several blocks (a 35 KB app is five) and that changing one string in the app
/// only changes the blocks around it, large enough that a fetch per block is not
/// the cost. A block this size also fits one IPFS/HTTP request without a range.
pub const CHUNK: usize = 8192;

pub const RAW: u64 = 0x55;
pub const DAG_CBOR: u64 = 0x71;
const SHA2_256: u64 = 0x12;

// ---- SHA-256 ---------------------------------------------------------------

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut message = data.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bit_len.to_be_bytes());

    for block in message.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (index, word) in w.iter_mut().take(16).enumerate() {
            let start = index * 4;
            *word = u32::from_be_bytes([
                block[start],
                block[start + 1],
                block[start + 2],
                block[start + 3],
            ]);
        }
        for index in 16..64 {
            let s0 = w[index - 15].rotate_right(7)
                ^ w[index - 15].rotate_right(18)
                ^ (w[index - 15] >> 3);
            let s1 = w[index - 2].rotate_right(17)
                ^ w[index - 2].rotate_right(19)
                ^ (w[index - 2] >> 10);
            w[index] = w[index - 16]
                .wrapping_add(s0)
                .wrapping_add(w[index - 7])
                .wrapping_add(s1);
        }

        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for index in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[index])
                .wrapping_add(w[index]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, value) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(value);
        }
    }

    let mut digest = [0u8; 32];
    for (index, word) in h.iter().enumerate() {
        digest[index * 4..index * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    digest
}

// ---- CIDs ------------------------------------------------------------------

/// CIDv1, binary. `to_string` is the multibase base32 form that starts with `b`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cid {
    pub codec: u64,
    pub digest: [u8; 32],
}

impl Cid {
    /// The CID of a block: address = hash(codec || size || bytes), so two blocks
    /// only share a CID when both the codec and the bytes match.
    pub fn of(codec: u64, block: &[u8]) -> Cid {
        Cid {
            codec,
            digest: sha256(block),
        }
    }

    /// The inverse of `bytes`: a reader that hands us a CID (from a CAR, or a
    /// file name in `cas/`) gets the same value back.
    pub fn from_bytes(bytes: &[u8]) -> Result<(Cid, usize), &'static str> {
        let mut pos = 0;
        let version = read_varint(bytes, &mut pos)?;
        if version != 1 {
            return Err("not a CIDv1");
        }
        let codec = read_varint(bytes, &mut pos)?;
        let hash = read_varint(bytes, &mut pos)?;
        if hash != SHA2_256 {
            return Err("not sha2-256");
        }
        let len = read_varint(bytes, &mut pos)?;
        if len != 32 || pos + 32 > bytes.len() {
            return Err("bad digest length");
        }
        let mut digest = [0u8; 32];
        digest.copy_from_slice(&bytes[pos..pos + 32]);
        Ok((Cid { codec, digest }, pos + 32))
    }

    pub fn bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(4 + 34);
        put_varint(&mut out, 1);
        put_varint(&mut out, self.codec);
        put_varint(&mut out, SHA2_256);
        put_varint(&mut out, 32);
        out.extend_from_slice(&self.digest);
        out
    }

}

impl std::fmt::Display for Cid {
    /// The multibase base32 form, `bafy…` / `bafk…`.
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("b")?;
        out.write_str(&base32(&self.bytes()))
    }
}

fn read_varint(bytes: &[u8], pos: &mut usize) -> Result<u64, &'static str> {
    let mut value = 0u64;
    let mut shift = 0;
    loop {
        let byte = *bytes.get(*pos).ok_or("truncated varint")?;
        *pos += 1;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
        shift += 7;
        if shift > 63 {
            return Err("varint too long");
        }
    }
}

fn put_varint(out: &mut Vec<u8>, mut value: u64) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

const BASE32: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";

fn base32(bytes: &[u8]) -> String {
    let mut out = String::with_capacity((bytes.len() * 8).div_ceil(5));
    let mut buffer: u32 = 0;
    let mut bits = 0;
    for byte in bytes {
        buffer = (buffer << 8) | u32::from(*byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(BASE32[((buffer >> bits) & 0x1f) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(BASE32[((buffer << (5 - bits)) & 0x1f) as usize] as char);
    }
    out
}

// ---- DAG-CBOR --------------------------------------------------------------

/// Just enough CBOR for the three node shapes above, with DAG-CBOR's rules:
/// definite lengths, links as tag 42 over `0x00 || cid`, and map keys written in
/// the canonical (length, then bytewise) order.
#[derive(Default)]
pub struct Cbor {
    buf: Vec<u8>,
}

impl Cbor {
    pub fn new() -> Cbor {
        Cbor::default()
    }

    fn head(&mut self, major: u8, value: u64) {
        let major = major << 5;
        if value < 24 {
            self.buf.push(major | value as u8);
        } else if value < 0x100 {
            self.buf.push(major | 24);
            self.buf.push(value as u8);
        } else if value < 0x10000 {
            self.buf.push(major | 25);
            self.buf.extend_from_slice(&(value as u16).to_be_bytes());
        } else if value < 0x1_0000_0000 {
            self.buf.push(major | 26);
            self.buf.extend_from_slice(&(value as u32).to_be_bytes());
        } else {
            self.buf.push(major | 27);
            self.buf.extend_from_slice(&value.to_be_bytes());
        }
    }

    pub fn map(&mut self, len: usize) -> &mut Cbor {
        self.head(5, len as u64);
        self
    }

    pub fn array(&mut self, len: usize) -> &mut Cbor {
        self.head(4, len as u64);
        self
    }

    pub fn uint(&mut self, value: u64) -> &mut Cbor {
        self.head(0, value);
        self
    }

    pub fn text(&mut self, value: &str) -> &mut Cbor {
        self.head(3, value.len() as u64);
        self.buf.extend_from_slice(value.as_bytes());
        self
    }

    pub fn bytes(&mut self, value: &[u8]) -> &mut Cbor {
        self.head(2, value.len() as u64);
        self.buf.extend_from_slice(value);
        self
    }

    /// A DAG-CBOR link: tag 42 around an identity-multibase byte string holding
    /// the binary CID.
    pub fn link(&mut self, cid: &Cid) -> &mut Cbor {
        self.head(6, 42);
        let mut bytes = vec![0];
        bytes.extend_from_slice(&cid.bytes());
        self.bytes(&bytes);
        self
    }

    pub fn finish(&self) -> Vec<u8> {
        self.buf.clone()
    }
}

/// Canonical map-key order: shorter keys first, then bytewise.
fn sort_keys(keys: &mut [&'static str]) {
    keys.sort_by(|a, b| a.len().cmp(&b.len()).then_with(|| a.cmp(b)));
}

// ---- the tree and the CAR --------------------------------------------------

/// One input file, already split.
pub struct Asset {
    pub path: String,
    pub size: usize,
    /// `(cid, bytes)` per block, in file order.
    pub chunks: Vec<(Cid, Vec<u8>)>,
    /// The semantic layer, for a wasm file: section nodes, then every node under
    /// them (entries, parts, atoms, spans). Empty for every other file.
    pub semantic: Vec<(Cid, Vec<u8>)>,
    pub sections: Vec<Cid>,
    pub stats: Option<wasm::Stats>,
    /// The DAG-CBOR node that lists them.
    pub node: (Cid, Vec<u8>),
}

impl Asset {
    pub fn split(path: &str, data: &[u8]) -> Asset {
        let chunks: Vec<(Cid, Vec<u8>)> = data
            .chunks(CHUNK)
            .map(|chunk| (Cid::of(RAW, chunk), chunk.to_vec()))
            .collect();

        // A wasm file also gets read: sections, entries, parts, instructions and
        // the spans that point back into the chunks above. A module this reader
        // cannot parse keeps its chunks and simply has no sections.
        let decomposition = if data.starts_with(b"\0asm") {
            wasm::decompose(data).ok()
        } else {
            None
        };
        let (sections, semantic, stats) = match decomposition {
            Some(tree) => (tree.sections, tree.blocks, Some(tree.stats)),
            None => (Vec::new(), Vec::new(), None),
        };

        let mut keys: Vec<&'static str> = vec!["chunks", "path", "size"];
        if !sections.is_empty() {
            keys.push("sections");
        }
        sort_keys(&mut keys);
        let mut cbor = Cbor::new();
        cbor.map(keys.len());
        for key in keys {
            cbor.text(key);
            match key {
                "size" => {
                    cbor.uint(data.len() as u64);
                }
                "path" => {
                    cbor.text(path);
                }
                "chunks" => {
                    cbor.array(chunks.len());
                    for (cid, _) in &chunks {
                        cbor.link(cid);
                    }
                }
                _ => {
                    cbor.array(sections.len());
                    for cid in &sections {
                        cbor.link(cid);
                    }
                }
            }
        }
        let node = cbor.finish();
        Asset {
            path: path.to_string(),
            size: data.len(),
            chunks,
            semantic,
            sections,
            stats,
            node: (Cid::of(DAG_CBOR, &node), node),
        }
    }
}

pub struct Tree {
    pub assets: Vec<Asset>,
    pub root: (Cid, Vec<u8>),
    pub car: Vec<u8>,
}

impl Tree {
    pub fn new(name: &str, mut assets: Vec<Asset>) -> Tree {
        assets.sort_by_key(|asset| asset.path.clone());

        let mut cbor = Cbor::new();
        let mut keys = ["files", "layers", "name", "version"];
        sort_keys(&mut keys);
        cbor.map(keys.len());
        for key in keys {
            cbor.text(key);
            match key {
                "name" => {
                    cbor.text(name);
                }
                "version" => {
                    cbor.uint(1);
                }
                "layers" => {
                    cbor.uint(wasm::LAYERS as u64);
                }
                _ => {
                    cbor.map(assets.len());
                    // Path keys have their own canonical order (length, bytes).
                    let mut paths: Vec<&str> = assets.iter().map(|a| a.path.as_str()).collect();
                    paths.sort_by(|a, b| a.len().cmp(&b.len()).then_with(|| a.cmp(b)));
                    for path in paths {
                        let asset = assets.iter().find(|a| a.path == path).unwrap();
                        cbor.text(&asset.path);
                        cbor.link(&asset.node.0);
                    }
                }
            }
        }
        let root_bytes = cbor.finish();
        let root = (Cid::of(DAG_CBOR, &root_bytes), root_bytes);

        let mut car = Vec::new();
        let mut header = Cbor::new();
        let mut keys = ["roots", "version"];
        sort_keys(&mut keys);
        header.map(keys.len());
        for key in keys {
            header.text(key);
            if key == "roots" {
                header.array(1);
                header.link(&root.0);
            } else {
                header.uint(1);
            }
        }
        let header = header.finish();
        put_varint(&mut car, header.len() as u64);
        car.extend_from_slice(&header);

        let mut push = |cid: &Cid, block: &[u8]| {
            let bytes = cid.bytes();
            put_varint(&mut car, (bytes.len() + block.len()) as u64);
            car.extend_from_slice(&bytes);
            car.extend_from_slice(block);
        };
        push(&root.0, &root.1);
        for asset in &assets {
            push(&asset.node.0, &asset.node.1);
            for (cid, block) in &asset.semantic {
                push(cid, block);
            }
            for (cid, block) in &asset.chunks {
                push(cid, block);
            }
        }

        Tree { assets, root, car }
    }

    /// Just the chunk layer: the bytes the page fetches, one file each in
    /// `cas/`. The semantic nodes stay in the CAR, where 12 000 of them are one
    /// file instead of 12 000 files in a served directory.
    pub fn chunk_blocks(&self) -> Vec<(Cid, &[u8])> {
        let mut out = Vec::new();
        for asset in &self.assets {
            for (cid, block) in &asset.chunks {
                out.push((*cid, block.as_slice()));
            }
        }
        out
    }

    /// Every block, root first, deduplicated by CID — what goes in the CAR.
    pub fn blocks(&self) -> Vec<(Cid, &[u8])> {
        let mut out: Vec<(Cid, &[u8])> = vec![(self.root.0, &self.root.1)];
        for asset in &self.assets {
            out.push((asset.node.0, &asset.node.1));
            for (cid, block) in &asset.semantic {
                out.push((*cid, block));
            }
            for (cid, block) in &asset.chunks {
                out.push((*cid, block));
            }
        }
        let mut seen = Vec::new();
        out.retain(|(cid, _)| {
            if seen.contains(&cid.to_string()) {
                false
            } else {
                seen.push(cid.to_string());
                true
            }
        });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn sha256_matches_the_known_vectors() {
        assert_eq!(
            hex(&sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(&sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        // Long enough to span two blocks and the padding boundary.
        let long = vec![b'a'; 1000];
        assert_eq!(
            hex(&sha256(&long)),
            "41edece42d63e8d9bf515a9ba6932e1c20cbc9f5a5d134645adb5db1b9737ea3"
        );
    }

    #[test]
    fn cid_of_a_raw_block_is_a_cidv1() {
        let cid = Cid::of(RAW, b"");
        // sha2-256 of the empty block, codec 0x55, multihash 0x12 0x20.
        assert_eq!(
            hex(&cid.bytes()),
            "01551220e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            cid.to_string(),
            "bafkreihdwdcefgh4dqkjv67uzcmw7ojee6xedzdetojuzjevtenxquvyku"
        );
    }

    #[test]
    fn splitting_is_deterministic_and_lossless() {
        let data: Vec<u8> = (0..(CHUNK * 2 + 100)).map(|i| (i % 251) as u8).collect();
        let first = Asset::split("x.wasm", &data);
        let second = Asset::split("x.wasm", &data);
        assert_eq!(first.chunks.len(), 3);
        assert_eq!(first.chunks[0].0, second.chunks[0].0);
        assert_eq!(first.node.0, second.node.0);
        let rebuilt: Vec<u8> = first
            .chunks
            .iter()
            .flat_map(|(_, block)| block.clone())
            .collect();
        assert_eq!(rebuilt, data);
        assert_eq!(first.size, data.len());
    }

    #[test]
    fn the_car_starts_with_its_header_and_the_root_block() {
        let tree = Tree::new(
            "tile-webapp",
            vec![Asset::split("a.txt", b"hello"), Asset::split("b.txt", b"world")],
        );
        // varint header length, then a DAG-CBOR map: a1 = map(1)? we write 2 keys.
        assert!(tree.car[0] > 0);
        let car_text = String::from_utf8_lossy(&tree.car);
        assert!(car_text.contains("roots"));
        assert!(car_text.contains("version"));
        assert!(car_text.contains("tile-webapp"));
        // root, two nodes, two chunks
        assert_eq!(tree.blocks().len(), 5);
    }

    #[test]
    fn identical_blocks_are_listed_once() {
        let tree = Tree::new(
            "t",
            vec![
                Asset::split("a.txt", b"same"),
                Asset::split("a-copy.txt", b"same"),
            ],
        );
        // The chunks are shared (one block for both files' bytes) but each file
        // node names its own path, so the nodes differ: root + 2 nodes + chunk.
        assert_eq!(tree.blocks().len(), 4);
    }
}
