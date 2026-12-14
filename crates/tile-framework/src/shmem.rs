//! Shared memory (shmem) storage for objects, with version trees.
//!
//! All tile objects and page layouts are stored in shared memory segments,
//! keyed by content-addressed CID. Each segment carries a version tree so that
//! updates to an object propagate to all consumers without re-reading the source.

/// A shared memory object keyed by a content-addressed CID.
#[derive(Clone, Debug)]
pub struct ShmemObject {
    pub cid: String,
    pub content: Vec<u8>,
    pub version_tree: VersionTree,
}

/// A version tree node: id, parent, content hash.
#[derive(Clone, Debug)]
pub struct VersionNode {
    pub id: u64,
    pub parent_id: Option<u64>,
    pub content_hash: String,
}

/// A version tree: all versions of an object.
#[derive(Clone, Debug)]
pub struct VersionTree {
    pub nodes: Vec<VersionNode>,
    pub head: u64,
}

impl VersionTree {
    pub fn new() -> Self {
        VersionTree { nodes: Vec::new(), head: 0 }
    }

    pub fn root_id(&self) -> Option<u64> {
        self.nodes.first().map(|n| n.id)
    }

    /// Add a new version as a child of `parent_id`. Returns the new version id.
    pub fn add_version(&mut self, parent_id: Option<u64>, content: &[u8]) -> u64 {
        self.head += 1;
        let id = self.head;
        self.nodes.push(VersionNode {
            id,
            parent_id,
            content_hash: simple_hash(content).to_string(),
        });
        id
    }
}

/// Content-addressed hash for shmem objects (simple FNV-1a, not cryptographic).
fn simple_hash(bytes: &[u8]) -> u32 {
    let mut acc: u32 = 2166136261;
    for b in bytes {
        acc ^= u32::from(*b);
        acc = acc.wrapping_mul(16777619);
    }
    acc
}

/// Edit a shmem object: write new content and create a version tree entry.
pub fn shmem_edit(
    objects: &mut Vec<ShmemObject>,
    cid: &str,
    new_content: Vec<u8>,
) -> u64 {
    // Find existing object by cid or create new
    if let Some(obj) = objects.iter_mut().find(|o| o.cid == cid) {
        obj.content = new_content.clone();
        let version_id = obj.version_tree.add_version(None, &new_content);
        version_id
    } else {
        let mut tree = VersionTree::new();
        let version_id = tree.add_version(None, &new_content);
        objects.push(ShmemObject {
            cid: cid.to_string(),
            content: new_content,
            version_tree: tree,
        });
        version_id
    }
}

/// Read the version history for a shmem object.
pub fn shmem_version<'a>(objects: &'a [ShmemObject], cid: &str) -> Option<&'a VersionTree> {
    objects.iter().find(|o| o.cid == cid).map(|o| &o.version_tree)
}
