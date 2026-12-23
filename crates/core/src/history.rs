//! Undo and redo: a tree of document states joined by reversible deltas.
//!
//! Each node is a state of the document. The edge from a node's parent to
//! it holds what turns the parent's state into the node's, and the same
//! data turns it back:
//!
//! - a pixel operation (pencil, brush, fill, paste) stores, for each
//!   64x64 tile it wrote, the XOR of the tile's pixels before and after,
//!   which undoes and redoes alike. A tile whose delta is zero is dropped,
//!   a delta that is one repeated value is stored as that value, and the
//!   rest wait raw until a compression job turns them into LZ4 blocks;
//! - invert, the flips and the quarter turns store only the operation,
//!   since each is exactly invertible;
//! - a canvas resize or crop stores the strips of the old image it cut
//!   off, and redoes by resizing again;
//! - replacing the image with one of another size (stretch, skew, any
//!   image computed elsewhere) stores both images; a replacement of the
//!   same size is stored as tile deltas.
//!
//! The tree behaves as jspaint's (`functions.js`: `undoable`, `undo`,
//! `redo`, `go_to_history_node`); the tests' `JsNav` is jspaint's history
//! navigation ported from `functions.js` (MIT; see THIRD-PARTY-NOTICES.md).
//! Committing after an undo adds a sibling branch and keeps the old one. `go_to` reaches any node through the
//! common ancestor. Undo and redo skip soft nodes, but undo stops at the
//! root and redo at the end of the redo chain. Redo follows the chain that
//! jspaint keeps in `redos`: after each move it is rebuilt from the new
//! current node by taking, at each level, the child on the path to the
//! deepest node of the previous chain (or to the node just left, when
//! that chain was empty), else the oldest child. In effect redo retraces
//! the branch the user came back from.
//!
//! # Driving it from the app
//!
//! ```text
//! mouse down             history.begin(&mut doc)
//! mouse moves            write through Document's methods
//! mouse up               history.commit(&mut doc, "Pencil", meta)
//! other button, Esc      history.cancel(&mut doc)
//! Image menu             history.apply(&mut doc, ImageOp::Invert, "Invert Colors", meta)
//! Ctrl+Z, Ctrl+Y         history.undo(&mut doc), history.redo(&mut doc)
//! History window         history.go_to(&mut doc, id)
//! after any of these     while let Some(job) = history.take_compress_job(LIMIT) { hand job to a worker }
//! on the worker          let done = job.run(); hand done back
//! back on the UI thread  history.finish_compress_job(done)
//! ```
//!
//! Commit does one pass over the tiles the operation touched and never
//! compresses; compression happens in jobs that hold only shared,
//! immutable copies of the data, so the user can keep drawing, undoing
//! and redoing while a job runs, and a result for data that has meanwhile
//! been evicted or amended is dropped. `compress_all` is the synchronous
//! path. `undo`, `redo` and `go_to` report whether the size changed, and
//! [`Document::size_epoch`] counts size changes for anyone who missed it;
//! every pixel they change is marked dirty.
//!
//! History is capped in bytes: [`set_budget`](History::set_budget). Over
//! the budget, the oldest node that can go is removed, again and again. A
//! node can go when it is a leaf other than the current node (the end of
//! an abandoned branch or of the redo chain), or when it is the root, is
//! not the current node and has one child: that child becomes the root,
//! and the oldest undo step, its edge, goes with the old root. Every node
//! is younger than its ancestors, so the root goes whenever it can: undo
//! steps go from the oldest on, which the user is least likely to want
//! back, while the redo chain just undone and other branches go, oldest
//! leaf first, only while the root cannot, because it is the current node
//! or the point they branch off. The current state always stays.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap, HashSet, VecDeque};
use std::sync::Arc;

use crate::document::{Document, ImageOp, OldPixels, Rect, SavedTile, TILE};
use crate::par;

/// Pixels per LZ4 block. A stored region larger than this is compressed
/// in pieces, so a job's scratch memory stays this small whatever the
/// region's size.
const PIECE: usize = 64 * 1024;

/// A node of the history. Ids are never reused; a larger id is a younger
/// node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeId(u64);

/// What a move through the history did to the document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Moved {
    /// Edges applied on the way; 0 when the target was already current.
    pub edges: usize,
    /// The width or height changed: resize whatever is sized to the image.
    pub resized: bool,
}

/// Stored pixels: a tile's XOR delta, or a region of an image.
#[derive(Debug)]
enum Blob {
    /// Not compressed yet, or LZ4 made it no smaller. Shared so that a
    /// compression job can read it on a worker while undo reads it here.
    Raw(Arc<Vec<u32>>),
    /// LZ4 blocks of `PIECE` pixels each, the last one shorter; `len` is
    /// the pixel count.
    Lz4 { pieces: Vec<Box<[u8]>>, len: usize },
    /// An amended tile's old slot, no longer referenced.
    Freed,
}

impl Blob {
    fn raw(px: Vec<u32>) -> Self {
        Blob::Raw(Arc::new(px))
    }

    fn bytes(&self) -> usize {
        match self {
            Blob::Raw(px) => px.capacity() * 4,
            Blob::Lz4 { pieces, .. } => pieces.iter().map(|p| p.len() + size_of::<Box<[u8]>>()).sum(),
            Blob::Freed => 0,
        }
    }

    /// The pixels, decompressed into `scratch` if need be.
    fn pixels<'a>(&'a self, scratch: &'a mut Scratch) -> &'a [u32] {
        match self {
            Blob::Raw(px) => px,
            Blob::Lz4 { pieces, len } => {
                unpack(pieces, *len, &mut scratch.bytes, &mut scratch.px);
                &scratch.px
            }
            Blob::Freed => unreachable!("a freed blob is not referenced"),
        }
    }

    fn to_vec(&self, scratch: &mut Scratch) -> Vec<u32> {
        match self {
            Blob::Raw(px) => px.to_vec(),
            Blob::Lz4 { pieces, len } => {
                let mut out = Vec::new();
                unpack(pieces, *len, &mut scratch.bytes, &mut out);
                out
            }
            Blob::Freed => unreachable!("a freed blob is not referenced"),
        }
    }
}

#[derive(Default)]
struct Scratch {
    bytes: Vec<u8>,
    px: Vec<u32>,
}

/// LZ4-compresses `px` as little-endian bytes, `PIECE` pixels per block.
fn pack(px: &[u32], bytes: &mut Vec<u8>, out: &mut Vec<u8>) -> Vec<Box<[u8]>> {
    px.chunks(PIECE)
        .map(|chunk| {
            bytes.clear();
            bytes.extend(chunk.iter().flat_map(|p| p.to_le_bytes()));
            out.resize(lz4_flex::block::get_maximum_output_size(bytes.len()), 0);
            let n = lz4_flex::block::compress_into(bytes, out).expect("the output is sized for the worst case");
            out[..n].into()
        })
        .collect()
}

/// Reverses [`pack`] into `out`.
fn unpack(pieces: &[Box<[u8]>], len: usize, bytes: &mut Vec<u8>, out: &mut Vec<u32>) {
    out.clear();
    out.reserve(len);
    for (i, piece) in pieces.iter().enumerate() {
        let n = PIECE.min(len - i * PIECE) * 4;
        bytes.resize(n, 0);
        let got = lz4_flex::block::decompress_into(piece, bytes).expect("undo data is corrupt");
        assert_eq!(got, n, "undo data is corrupt");
        out.extend(bytes.as_chunks::<4>().0.iter().map(|&b| u32::from_le_bytes(b)));
    }
}

#[derive(Clone, Copy, Debug)]
enum TileData {
    /// Every pixel of the delta is this value. Zero only transiently,
    /// while an amend marks a tile for removal.
    Uniform(u32),
    /// The delta is the node's blob at this index.
    Blob(u32),
}

#[derive(Clone, Copy, Debug)]
struct TileDelta {
    tile: u32,
    data: TileData,
}

/// A rectangle of an image kept in one blob, row after row.
#[derive(Clone, Copy, Debug)]
struct Region {
    rect: Rect,
    blob: u32,
}

#[derive(Debug)]
enum Edge {
    Root,
    /// The XOR of the parent's pixels and this node's, per tile, sorted by
    /// tile; tiles that did not change are absent.
    Tiles(Vec<TileDelta>),
    /// An exactly invertible whole-image operation: invert, a flip or a
    /// rotation.
    Op(ImageOp),
    /// `ImageOp::ResizeCanvas` from the parent's size to this node's. `cut`
    /// holds the parts of the parent's image that fell outside the new
    /// canvas, in the parent's coordinates.
    Canvas {
        old_w: u32,
        old_h: u32,
        dx: i32,
        dy: i32,
        fill: u32,
        cut: Vec<Region>,
    },
    /// A replacement that changed the size: both whole images, as blob
    /// indices.
    Replace {
        old_w: u32,
        old_h: u32,
        old: u32,
        new: u32,
    },
}

struct Node<M> {
    parent: Option<NodeId>,
    /// Oldest first.
    children: Vec<NodeId>,
    name: String,
    meta: M,
    soft: bool,
    width: u32,
    height: u32,
    edge: Edge,
    blobs: Vec<Blob>,
    /// What `History::remeasure` last made of it; `History::bytes` is the
    /// sum of these.
    bytes: usize,
}

impl<M> Node<M> {
    /// Memory held by the node: its own size (the caller's metadata
    /// counted by its inline size; `History::meta_bytes` has the rest), its
    /// vectors' capacities and its stored pixels, compressed or not.
    fn measure(&self) -> usize {
        let edge = match &self.edge {
            Edge::Tiles(t) => t.capacity() * size_of::<TileDelta>(),
            Edge::Canvas { cut, .. } => cut.capacity() * size_of::<Region>(),
            _ => 0,
        };
        size_of::<Self>()
            + self.name.capacity()
            + self.children.capacity() * size_of::<NodeId>()
            + self.blobs.capacity() * size_of::<Blob>()
            + edge
            + self.blobs.iter().map(Blob::bytes).sum::<usize>()
    }
}

/// The history of one document. `M` is whatever the caller keeps per
/// state (selection, colours, a timestamp): History stores it and hands it
/// back, nothing more.
pub struct History<M = ()> {
    nodes: BTreeMap<NodeId, Node<M>>,
    next_id: u64,
    root: NodeId,
    current: NodeId,
    /// The deepest node of the redo chain: `current` itself when there is
    /// nothing to redo, else a descendant of it. jspaint's `redos[0]`.
    tip: NodeId,
    /// See [`set_meta_bytes`](Self::set_meta_bytes).
    meta_bytes: fn(&M, Option<&M>) -> usize,
    open: bool,
    budget: usize,
    bytes: usize,
    /// Raw blobs not yet handed to a compression job, oldest first.
    /// Entries for evicted nodes or replaced blobs are skipped when met.
    queue: VecDeque<(NodeId, u32)>,
}

/// Raw blobs to compress, taken from a [`History`] with
/// [`take_compress_job`](History::take_compress_job). It shares the data
/// rather than borrowing it, so it can be sent to a worker thread.
pub struct CompressJob {
    items: Vec<JobItem>,
}

struct JobItem {
    node: NodeId,
    blob: u32,
    px: Arc<Vec<u32>>,
}

/// A finished [`CompressJob`], for
/// [`finish_compress_job`](History::finish_compress_job).
pub struct Compressed {
    items: Vec<(JobItem, Vec<Box<[u8]>>)>,
}

impl CompressJob {
    /// Uncompressed size of the job, in bytes.
    pub fn bytes(&self) -> usize {
        self.items.iter().map(|i| i.px.len() * 4).sum()
    }

    /// Compresses the job's blobs. Touches nothing but the job, so it runs
    /// on any thread.
    pub fn run(self) -> Compressed {
        let mut bytes = Vec::new();
        let mut out = Vec::new();
        let items = self
            .items
            .into_iter()
            .map(|item| {
                let pieces = pack(&item.px, &mut bytes, &mut out);
                (item, pieces)
            })
            .collect();
        Compressed { items }
    }
}

enum Delta {
    Zero,
    Uniform(u32),
    Raw(Vec<u32>),
}

/// The delta between `old` (the pixels of `r` before) and the document's
/// pixels in `r` now; a saved copy is turned into it in place. A
/// read-only pass first checks for one repeated value, so a tile that a
/// fill covered whole costs no writes and keeps no buffer.
fn delta(doc: &Document, r: Rect, old: OldPixels) -> Delta {
    let w = doc.width() as usize;
    let px = doc.pixels();
    let rw = r.w as usize;
    let at = |j: usize| (r.y as usize + j) * w + r.x as usize;
    let rows = || (0..r.h as usize).map(|j| &px[at(j)..at(j) + rw]);
    let mut old = match old {
        OldPixels::Pixels(old) => old,
        OldPixels::Uniform(u) => {
            let c = px[at(0)];
            if rows().all(|row| row.iter().all(|&p| p == c)) {
                return if u == c { Delta::Zero } else { Delta::Uniform(u ^ c) };
            }
            let mut out = Vec::with_capacity(rw * r.h as usize);
            rows().for_each(|row| out.extend(row.iter().map(|p| p ^ u)));
            return Delta::Raw(out);
        }
    };
    let v = old[0] ^ px[at(0)];
    let uniform =
        old.chunks_exact(rw).enumerate().all(|(j, o)| o.iter().zip(&px[at(j)..at(j) + rw]).all(|(a, b)| a ^ b == v));
    if uniform {
        return if v == 0 { Delta::Zero } else { Delta::Uniform(v) };
    }
    for (j, o) in old.chunks_exact_mut(rw).enumerate() {
        for (a, b) in o.iter_mut().zip(&px[at(j)..at(j) + rw]) {
            *a ^= b;
        }
    }
    Delta::Raw(old)
}

fn classify(px: Vec<u32>) -> Delta {
    let v = px[0];
    if px.iter().all(|&p| p == v) { if v == 0 { Delta::Zero } else { Delta::Uniform(v) } } else { Delta::Raw(px) }
}

/// Turns an operation's saved tiles into XOR deltas against the
/// document's pixels now, adding the raw ones to `blobs`.
fn diff(doc: &Document, saved: Vec<SavedTile>, blobs: &mut Vec<Blob>) -> Vec<TileDelta> {
    // Each tile's delta reads only that tile: a change over a large
    // picture computes them on several threads.
    let tile = (TILE * TILE) as usize;
    let deltas = par::map(saved, tile, |t| (t.index, delta(doc, doc.tile_rect(t.index), t.old)));
    let mut out: Vec<TileDelta> = deltas
        .into_iter()
        .filter_map(|(index, d)| {
            let data = match d {
                Delta::Zero => return None,
                Delta::Uniform(v) => TileData::Uniform(v),
                Delta::Raw(px) => {
                    blobs.push(Blob::raw(px));
                    TileData::Blob(blobs.len() as u32 - 1)
                }
            };
            Some(TileDelta { tile: index, data })
        })
        .collect();
    out.sort_unstable_by_key(|d| d.tile);
    out
}

/// The pixels of `r` in a `w`-wide image `px`, row after row.
fn copy_rect(px: &[u32], w: usize, r: Rect) -> Vec<u32> {
    let mut out = Vec::with_capacity(r.w as usize * r.h as usize);
    for y in r.y as usize..r.bottom() as usize {
        out.extend_from_slice(&px[y * w + r.x as usize..y * w + r.right() as usize]);
    }
    out
}

/// Writes `src` (`r.w` pixels per row) into `r` of a `w`-wide image.
fn paste(px: &mut [u32], w: usize, r: Rect, src: &[u32]) {
    for (j, row) in src.chunks_exact(r.w as usize).enumerate() {
        let at = (r.y as usize + j) * w + r.x as usize;
        px[at..at + row.len()].copy_from_slice(row);
    }
}

/// The parts of an `old_w` x `old_h` image that a `new_w` x `new_h` canvas
/// with the image's corner at (`dx`, `dy`) does not keep, in the image's
/// coordinates: the whole image, or up to four strips around the kept
/// part.
fn cut_rects(old_w: u32, old_h: u32, new_w: u32, new_h: u32, dx: i32, dy: i32) -> Vec<Rect> {
    let old = Rect::new(0, 0, old_w as i32, old_h as i32);
    let kept = old.intersect(&Rect::new(-dx, -dy, new_w as i32, new_h as i32));
    if kept.is_empty() {
        return vec![old];
    }
    [
        Rect::new(0, 0, old.w, kept.y),
        Rect::new(0, kept.bottom(), old.w, old.h - kept.bottom()),
        Rect::new(0, kept.y, kept.x, kept.h),
        Rect::new(kept.right(), kept.y, old.w - kept.right(), kept.h),
    ]
    .into_iter()
    .filter(|r| !r.is_empty())
    .collect()
}

fn inverse(op: ImageOp) -> ImageOp {
    match op {
        ImageOp::Rotate(t) => ImageOp::Rotate(t.inverse()),
        ImageOp::Invert | ImageOp::FlipHorizontal | ImageOp::FlipVertical => op,
        ImageOp::ResizeCanvas { .. } | ImageOp::Crop(_) => unreachable!("stored as Edge::Canvas"),
    }
}

impl<M> History<M> {
    /// A history whose root is the document's present state, named `name`.
    pub fn new(doc: &Document, name: impl Into<String>, meta: M) -> Self {
        assert!(!doc.is_recording(), "the document has an operation open");
        let root = NodeId(0);
        let mut node = Node {
            parent: None,
            children: Vec::new(),
            name: name.into(),
            meta,
            soft: false,
            width: doc.width(),
            height: doc.height(),
            edge: Edge::Root,
            blobs: Vec::new(),
            bytes: 0,
        };
        node.bytes = node.measure();
        let bytes = node.bytes;
        Self {
            nodes: BTreeMap::from([(root, node)]),
            next_id: 1,
            root,
            current: root,
            tip: root,
            meta_bytes: |_, _| 0,
            open: false,
            budget: usize::MAX,
            bytes,
            queue: VecDeque::new(),
        }
    }

    // ---- The tree, for the History window. Ids must be live (`contains`).

    pub fn root(&self) -> NodeId {
        self.root
    }

    pub fn current(&self) -> NodeId {
        self.current
    }

    pub fn contains(&self, id: NodeId) -> bool {
        self.nodes.contains_key(&id)
    }

    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// Every live node, oldest first.
    pub fn ids(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.nodes.keys().copied()
    }

    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.node(id).parent
    }

    /// Oldest first.
    pub fn children(&self, id: NodeId) -> &[NodeId] {
        &self.node(id).children
    }

    pub fn name(&self, id: NodeId) -> &str {
        &self.node(id).name
    }

    pub fn meta(&self, id: NodeId) -> &M {
        &self.node(id).meta
    }

    /// Whether undo and redo pass over the node (jspaint's `soft`); the
    /// History window still reaches it.
    pub fn is_soft(&self, id: NodeId) -> bool {
        self.node(id).soft
    }

    pub fn set_soft(&mut self, id: NodeId, soft: bool) {
        self.node_mut(id).soft = soft;
    }

    /// The image size at the node.
    pub fn size(&self, id: NodeId) -> (u32, u32) {
        let n = self.node(id);
        (n.width, n.height)
    }

    /// Memory the node holds, counted as in [`bytes`](Self::bytes).
    pub fn node_bytes(&self, id: NodeId) -> usize {
        self.node(id).bytes
    }

    pub fn can_undo(&self) -> bool {
        self.node(self.current).parent.is_some()
    }

    pub fn can_redo(&self) -> bool {
        self.tip != self.current
    }

    /// The nodes successive redos pass through, soft ones included,
    /// nearest first.
    pub fn redo_path(&self) -> Vec<NodeId> {
        let mut path: Vec<NodeId> = self.ancestors_or_self(self.tip).take_while(|&n| n != self.current).collect();
        path.reverse();
        path
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    // ---- Recording operations.

    /// Opens an operation: from here until `commit`, `amend` or `cancel`,
    /// the document saves each tile's old pixels before its first write.
    pub fn begin(&mut self, doc: &mut Document) {
        assert!(!self.open, "an operation is already open");
        self.check(doc);
        doc.begin_recording();
        self.open = true;
    }

    /// Closes the open operation into a new node, a child of the current
    /// one, which becomes current. Costs one pass over the touched tiles;
    /// compression is left to jobs. A node is made even if nothing
    /// changed, as jspaint does; the caller cancels instead if it knows.
    pub fn commit(&mut self, doc: &mut Document, name: impl Into<String>, meta: M) -> NodeId {
        let saved = self.close(doc);
        let mut blobs = Vec::new();
        let tiles = diff(doc, saved, &mut blobs);
        self.push(doc, Edge::Tiles(tiles), blobs, name.into(), meta)
    }

    /// Closes the open operation into the current node, so that the node
    /// now leads to the document as it is, and renames it; jspaint's
    /// `make_or_update_undoable`, for a drag that updates one step. Falls
    /// back to [`commit`](Self::commit) when the current node is the root,
    /// has children, or was not itself a pixel operation. Whether the
    /// operation belongs with the current node is the caller's test.
    pub fn amend(&mut self, doc: &mut Document, name: impl Into<String>, meta: M) -> NodeId {
        let id = self.current;
        let n = self.node(id);
        if n.parent.is_none() || !n.children.is_empty() || !matches!(n.edge, Edge::Tiles(_)) {
            return self.commit(doc, name, meta);
        }
        let saved = self.close(doc);
        let mut fresh_blobs = Vec::new();
        let fresh = diff(doc, saved, &mut fresh_blobs);
        let mut scratch = Scratch::default();
        let node = self.nodes.get_mut(&id).expect("current node");
        let Edge::Tiles(tiles) = &mut node.edge else { unreachable!("checked above") };
        let at: HashMap<u32, usize> = tiles.iter().enumerate().map(|(i, t)| (t.tile, i)).collect();
        let mut queued = Vec::new();
        for f in fresh {
            let Some(&i) = at.get(&f.tile) else {
                // A tile the node did not touch: its delta moves in as is.
                let data = match f.data {
                    TileData::Uniform(v) => TileData::Uniform(v),
                    TileData::Blob(b) => {
                        node.blobs.push(std::mem::replace(&mut fresh_blobs[b as usize], Blob::Freed));
                        queued.push(node.blobs.len() as u32 - 1);
                        TileData::Blob(node.blobs.len() as u32 - 1)
                    }
                };
                tiles.push(TileDelta { tile: f.tile, data });
                continue;
            };
            // parent ^ now = (parent ^ before) ^ (before ^ now).
            let r = doc.tile_rect(f.tile);
            let mut px = match f.data {
                TileData::Uniform(v) => vec![v; r.w as usize * r.h as usize],
                TileData::Blob(b) => match std::mem::replace(&mut fresh_blobs[b as usize], Blob::Freed) {
                    Blob::Raw(px) => Arc::unwrap_or_clone(px),
                    _ => unreachable!("fresh deltas are raw"),
                },
            };
            let slot = match tiles[i].data {
                TileData::Uniform(v) => {
                    px.iter_mut().for_each(|p| *p ^= v);
                    None
                }
                TileData::Blob(b) => {
                    for (p, o) in px.iter_mut().zip(node.blobs[b as usize].pixels(&mut scratch)) {
                        *p ^= o;
                    }
                    Some(b)
                }
            };
            tiles[i].data = match classify(px) {
                Delta::Zero => TileData::Uniform(0),
                Delta::Uniform(v) => TileData::Uniform(v),
                Delta::Raw(px) => {
                    let b = slot.unwrap_or_else(|| {
                        node.blobs.push(Blob::Freed);
                        node.blobs.len() as u32 - 1
                    });
                    node.blobs[b as usize] = Blob::raw(px);
                    queued.push(b);
                    TileData::Blob(b)
                }
            };
            if let (Some(b), TileData::Uniform(_)) = (slot, tiles[i].data) {
                node.blobs[b as usize] = Blob::Freed;
            }
        }
        tiles.retain(|t| !matches!(t.data, TileData::Uniform(0)));
        tiles.sort_unstable_by_key(|t| t.tile);
        node.name = name.into();
        node.meta = meta;
        self.queue.extend(queued.into_iter().map(|b| (id, b)));
        self.remeasure(id);
        self.enforce_budget();
        id
    }

    /// Aborts the open operation and puts back exactly the pixels it
    /// changed, marking them dirty. Returns whether one was open.
    pub fn cancel(&mut self, doc: &mut Document) -> bool {
        if !self.open {
            return false;
        }
        let saved = self.close(doc);
        doc.restore_tiles(saved);
        true
    }

    /// Applies a whole-image operation to the document as a new node.
    /// Invert, flips and rotations store nothing but the operation; a
    /// resize or crop stores the strips it cuts off (copied now,
    /// compressed by jobs).
    pub fn apply(&mut self, doc: &mut Document, op: ImageOp, name: impl Into<String>, meta: M) -> NodeId {
        assert!(!self.open, "commit or cancel the open operation first");
        self.check(doc);
        let (edge, blobs) = match op {
            ImageOp::ResizeCanvas { width, height, dx, dy, fill } => resize(doc, width, height, dx, dy, fill),
            ImageOp::Crop(r) => {
                let r = r.intersect(&doc.bounds());
                assert!(!r.is_empty(), "a crop keeps at least one pixel");
                resize(doc, r.w as u32, r.h as u32, -r.x, -r.y, 0)
            }
            ImageOp::Invert | ImageOp::FlipHorizontal | ImageOp::FlipVertical | ImageOp::Rotate(_) => {
                doc.apply(&op);
                (Edge::Op(op), Vec::new())
            }
        };
        self.push(doc, edge, blobs, name.into(), meta)
    }

    /// Puts a `width` x `height` image in place of the document's, as a new
    /// node: for Stretch/Skew, arbitrary rotation, or any image computed
    /// elsewhere.
    pub fn replace(
        &mut self,
        doc: &mut Document,
        width: u32,
        height: u32,
        pixels: Vec<u32>,
        name: impl Into<String>,
        meta: M,
    ) -> NodeId {
        assert!(!self.open, "commit or cancel the open operation first");
        self.check(doc);
        let (old_w, old_h) = (doc.width(), doc.height());
        let mut blobs = Vec::new();
        let edge = if (width, height) == (old_w, old_h) {
            let old = doc.replace(width, height, pixels);
            let saved = (0..doc.tile_count())
                .map(|index| SavedTile {
                    index,
                    old: OldPixels::Pixels(copy_rect(&old, width as usize, doc.tile_rect(index))),
                })
                .collect();
            Edge::Tiles(diff(doc, saved, &mut blobs))
        } else {
            let new = pixels.clone();
            blobs.push(Blob::raw(doc.replace(width, height, pixels)));
            blobs.push(Blob::raw(new));
            Edge::Replace { old_w, old_h, old: 0, new: 1 }
        };
        self.push(doc, edge, blobs, name.into(), meta)
    }

    // ---- Moving through the tree.

    /// Goes to the nearest ancestor that is not soft, or to the root.
    /// `None` at the root, and then an open operation stays open, as in
    /// jspaint.
    pub fn undo(&mut self, doc: &mut Document) -> Option<Moved> {
        let mut target = self.node(self.current).parent?;
        while self.node(target).soft {
            match self.node(target).parent {
                Some(p) => target = p,
                None => break,
            }
        }
        self.go_to(doc, target)
    }

    /// Goes down the redo chain to the first node that is not soft, or to
    /// its end. `None` when there is nothing to redo, and then an open
    /// operation stays open, as in jspaint.
    pub fn redo(&mut self, doc: &mut Document) -> Option<Moved> {
        let path = self.redo_path();
        let mut target = *path.first()?;
        for &n in &path[1..] {
            if !self.node(target).soft {
                break;
            }
            target = n;
        }
        self.go_to(doc, target)
    }

    /// Calls `visit` with each tile whose pixels differ between states `a`
    /// and `b`, and the XOR of the two there, row after row over
    /// `doc.tile_rect(tile)`; stops when `visit` returns false. XOR deltas
    /// compose, so the edges between the two states are folded per tile
    /// and steps that undo each other leave nothing. `None`, before any
    /// call, when an edge between them is not tile deltas (a whole-image
    /// operation, a canvas change, a replacement): this does not apply
    /// those. `doc` is the document in either state; its size is theirs.
    pub fn for_each_difference(
        &self,
        doc: &Document,
        a: NodeId,
        b: NodeId,
        mut visit: impl FnMut(u32, &[u32]) -> bool,
    ) -> Option<()> {
        let (up, down) = self.route(a, b);
        let mut by_tile: BTreeMap<u32, Vec<(NodeId, TileData)>> = BTreeMap::new();
        for &id in up.iter().chain(&down) {
            let Edge::Tiles(tiles) = &self.node(id).edge else { return None };
            for t in tiles {
                by_tile.entry(t.tile).or_default().push((id, t.data));
            }
        }
        let mut scratch = Scratch::default();
        let mut xor = Vec::new();
        for (tile, parts) in by_tile {
            let r = doc.tile_rect(tile);
            xor.clear();
            xor.resize(r.w as usize * r.h as usize, 0u32);
            for (id, data) in parts {
                match data {
                    TileData::Uniform(v) => xor.iter_mut().for_each(|p| *p ^= v),
                    TileData::Blob(i) => {
                        let px = self.node(id).blobs[i as usize].pixels(&mut scratch);
                        xor.iter_mut().zip(px).for_each(|(p, d)| *p ^= d);
                    }
                }
            }
            if xor.iter().any(|&p| p != 0) && !visit(tile, &xor) {
                break;
            }
        }
        Some(())
    }

    /// Makes `target` current: cancels any open operation, then undoes the
    /// edges up to the common ancestor and redoes those down to `target`,
    /// marking what they change dirty. `None` if `target` is no longer in
    /// the history.
    pub fn go_to(&mut self, doc: &mut Document, target: NodeId) -> Option<Moved> {
        if !self.contains(target) {
            return None;
        }
        self.cancel(doc);
        self.check(doc);
        let before = (doc.width(), doc.height());
        let (up, down) = self.route(self.current, target);
        let mut scratch = Scratch::default();
        for &id in &up {
            self.apply_edge(id, doc, false, &mut scratch);
        }
        for &id in &down {
            self.apply_edge(id, doc, true, &mut scratch);
        }
        let old_tip = self.tip;
        self.current = target;
        self.tip = self.walk(target, old_tip);
        Some(Moved { edges: up.len() + down.len(), resized: before != (doc.width(), doc.height()) })
    }

    // ---- Memory.

    /// Bytes the history holds: the sum of [`node_bytes`](Self::node_bytes).
    /// An open operation's saved tiles are not counted until it commits.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn budget(&self) -> usize {
        self.budget
    }

    /// Caps [`bytes`](Self::bytes), evicting at once if over; no cap until
    /// this is called.
    pub fn set_budget(&mut self, bytes: usize) {
        self.budget = bytes;
        self.enforce_budget();
    }

    /// `f(meta, parent)` gives the bytes a node's metadata keeps alive
    /// outside itself, leaving out what it shares with its parent's. They
    /// count towards the budget, except those of the current node: the
    /// caller is using them, so no eviction would free them.
    pub fn set_meta_bytes(&mut self, f: fn(&M, Option<&M>) -> usize) {
        self.meta_bytes = f;
        for id in self.nodes.keys().copied().collect::<Vec<_>>() {
            self.remeasure(id);
        }
        self.enforce_budget();
    }

    /// Whether what evicting nodes can free is over the budget.
    fn over_budget(&self) -> bool {
        let in_use = (self.meta_bytes)(&self.node(self.current).meta, None);
        self.bytes.saturating_sub(in_use) > self.budget
    }

    // ---- Compression.

    /// Uncompressed bytes waiting for a compression job.
    pub fn pending_compression(&self) -> usize {
        self.queue.iter().filter_map(|&(id, b)| self.raw_blob(id, b)).map(|px| px.len() * 4).sum()
    }

    /// Takes raw blobs, oldest first, until the next would bring the job
    /// over `max_bytes` (a job holds at least one); `None` if there is
    /// nothing to compress.
    pub fn take_compress_job(&mut self, max_bytes: usize) -> Option<CompressJob> {
        let mut items = Vec::new();
        let mut total = 0;
        while let Some(&(node, blob)) = self.queue.front() {
            let Some(px) = self.raw_blob(node, blob) else {
                self.queue.pop_front();
                continue;
            };
            let n = px.len() * 4;
            if !items.is_empty() && total + n > max_bytes {
                break;
            }
            total += n;
            items.push(JobItem { node, blob, px: Arc::clone(px) });
            self.queue.pop_front();
        }
        (!items.is_empty()).then_some(CompressJob { items })
    }

    /// Stores a job's results. A result whose node was evicted or whose
    /// blob was replaced since is dropped; a blob that LZ4 did not shrink
    /// stays raw.
    pub fn finish_compress_job(&mut self, done: Compressed) {
        for (item, pieces) in done.items {
            let Some(node) = self.nodes.get_mut(&item.node) else { continue };
            let Some(blob) = node.blobs.get_mut(item.blob as usize) else { continue };
            let Blob::Raw(px) = &*blob else { continue };
            if !Arc::ptr_eq(px, &item.px) {
                continue;
            }
            let packed = Blob::Lz4 { pieces, len: px.len() };
            if packed.bytes() >= blob.bytes() {
                continue;
            }
            *blob = packed;
            self.remeasure(item.node);
        }
    }

    /// Compresses everything waiting, on this thread.
    pub fn compress_all(&mut self) {
        while let Some(job) = self.take_compress_job(usize::MAX) {
            self.finish_compress_job(job.run());
        }
    }

    // ---- Internals.

    fn node(&self, id: NodeId) -> &Node<M> {
        self.nodes.get(&id).expect("no such history node")
    }

    fn node_mut(&mut self, id: NodeId) -> &mut Node<M> {
        self.nodes.get_mut(&id).expect("no such history node")
    }

    fn raw_blob(&self, id: NodeId, blob: u32) -> Option<&Arc<Vec<u32>>> {
        match self.nodes.get(&id)?.blobs.get(blob as usize)? {
            Blob::Raw(px) => Some(px),
            _ => None,
        }
    }

    fn check(&self, doc: &Document) {
        let n = self.node(self.current);
        assert_eq!(
            (doc.width(), doc.height()),
            (n.width, n.height),
            "the document is not in the state this history says is current"
        );
    }

    fn close(&mut self, doc: &mut Document) -> Vec<SavedTile> {
        assert!(self.open, "no operation is open");
        self.open = false;
        doc.take_recording().expect("begin and commit on the same document").tiles
    }

    fn push(&mut self, doc: &Document, edge: Edge, blobs: Vec<Blob>, name: String, meta: M) -> NodeId {
        let id = NodeId(self.next_id);
        self.next_id += 1;
        let parent = self.current;
        let node = Node {
            parent: Some(parent),
            children: Vec::new(),
            name,
            meta,
            soft: false,
            width: doc.width(),
            height: doc.height(),
            edge,
            blobs,
            bytes: 0,
        };
        self.queue.extend((0..node.blobs.len() as u32).map(|b| (id, b)));
        self.nodes.insert(id, node);
        self.node_mut(parent).children.push(id);
        self.remeasure(id);
        self.remeasure(parent);
        self.current = id;
        self.tip = id;
        self.enforce_budget();
        id
    }

    fn remeasure(&mut self, id: NodeId) {
        let n = self.node(id);
        let b = n.measure() + (self.meta_bytes)(&n.meta, n.parent.map(|p| &self.node(p).meta));
        self.bytes = self.bytes - n.bytes + b;
        self.node_mut(id).bytes = b;
    }

    fn ancestors_or_self(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        std::iter::successors(Some(id), |&n| self.node(n).parent)
    }

    /// The nodes whose edges lead from `from` to `to`: those to undo, from
    /// `from` upward, and those to redo, downward to `to`.
    fn route(&self, from: NodeId, to: NodeId) -> (Vec<NodeId>, Vec<NodeId>) {
        let (mut a, mut b) = (from, to);
        let mut da = self.ancestors_or_self(a).count();
        let mut db = self.ancestors_or_self(b).count();
        let (mut up, mut down) = (Vec::new(), Vec::new());
        let parent = |n| self.node(n).parent.expect("deeper than the common ancestor");
        while da > db {
            up.push(a);
            a = parent(a);
            da -= 1;
        }
        while db > da {
            down.push(b);
            b = parent(b);
            db -= 1;
        }
        while a != b {
            up.push(a);
            a = parent(a);
            down.push(b);
            b = parent(b);
        }
        down.reverse();
        (up, down)
    }

    /// The end of the redo chain from `from`: jspaint's rebuild of `redos`
    /// in `go_to_history_node`, which at each level takes the child on the
    /// path to `old_tip` if there is one, else the first (oldest) child.
    fn walk(&self, from: NodeId, old_tip: NodeId) -> NodeId {
        let mut n = if self.ancestors_or_self(old_tip).any(|a| a == from) { old_tip } else { from };
        while let Some(&c) = self.node(n).children.first() {
            n = c;
        }
        n
    }

    fn apply_edge(&self, id: NodeId, doc: &mut Document, forward: bool, scratch: &mut Scratch) {
        let node = self.node(id);
        match &node.edge {
            Edge::Root => unreachable!("the root has no edge"),
            Edge::Tiles(tiles) => {
                debug_assert_eq!((doc.width(), doc.height()), (node.width, node.height));
                for t in tiles {
                    let r = doc.tile_rect(t.tile);
                    match t.data {
                        TileData::Uniform(v) => doc.xor_rect_uniform(r, v),
                        TileData::Blob(b) => doc.xor_rect(r, node.blobs[b as usize].pixels(scratch)),
                    }
                }
            }
            &Edge::Op(op) => doc.apply(&if forward { op } else { inverse(op) }),
            &Edge::Canvas { old_w, old_h, dx, dy, fill, ref cut } => {
                if forward {
                    doc.resize_canvas(node.width, node.height, dx, dy, fill);
                    return;
                }
                let ow = old_w as usize;
                let mut old = vec![0u32; ow * old_h as usize];
                let kept = Rect::new(0, 0, old_w as i32, old_h as i32).intersect(&Rect::new(
                    -dx,
                    -dy,
                    node.width as i32,
                    node.height as i32,
                ));
                // An empty intersection can keep a height (only the columns
                // miss); `cut` then holds the whole image.
                let rows = if kept.is_empty() { 0..0 } else { kept.y..kept.bottom() };
                for y in rows {
                    let src = &doc.row((y + dy) as u32)[(kept.x + dx) as usize..(kept.right() + dx) as usize];
                    let at = y as usize * ow + kept.x as usize;
                    old[at..at + src.len()].copy_from_slice(src);
                }
                for region in cut {
                    paste(&mut old, ow, region.rect, node.blobs[region.blob as usize].pixels(scratch));
                }
                doc.replace(old_w, old_h, old);
            }
            &Edge::Replace { old_w, old_h, old, new } => {
                let (w, h, b) = if forward { (node.width, node.height, new) } else { (old_w, old_h, old) };
                doc.replace(w, h, node.blobs[b as usize].to_vec(scratch));
            }
        }
    }

    /// Evicts until within the budget, the oldest node that can go first:
    /// a leaf other than the current node (a parent becomes one once its
    /// last child goes), or the root while it is not the current node and
    /// has one child. A node in the middle of the path from the root to the
    /// current node cannot go, since the nodes below it are reached through
    /// its edge.
    fn enforce_budget(&mut self) {
        if !self.over_budget() {
            return;
        }
        let path: HashSet<NodeId> = self.ancestors_or_self(self.current).collect();
        let chain = self.redo_path();
        let mut leaves: BinaryHeap<Reverse<NodeId>> = self
            .nodes
            .iter()
            .filter(|(id, n)| n.children.is_empty() && !path.contains(id))
            .map(|(&id, _)| Reverse(id))
            .collect();
        while self.over_budget() {
            // Every node is younger than its ancestors, so the root, when
            // it can go, is the oldest node that can.
            if self.root != self.current && self.node(self.root).children.len() == 1 {
                self.drop_root();
            } else if let Some(Reverse(id)) = leaves.pop() {
                if let Some(p) = self.remove_leaf(id)
                    && !path.contains(&p)
                    && self.node(p).children.is_empty()
                {
                    leaves.push(Reverse(p));
                }
            } else {
                break;
            }
        }
        if !self.contains(self.tip) {
            let deepest = chain.iter().rev().copied().find(|&id| self.contains(id)).unwrap_or(self.current);
            self.tip = self.walk(self.current, deepest);
        }
        let nodes = &self.nodes;
        self.queue.retain(|(id, _)| nodes.contains_key(id));
    }

    /// Removes a leaf that is not the root; returns its parent.
    fn remove_leaf(&mut self, id: NodeId) -> Option<NodeId> {
        let node = self.nodes.remove(&id).expect("no such history node");
        debug_assert!(node.children.is_empty() && id != self.current);
        self.bytes -= node.bytes;
        let p = node.parent?;
        self.node_mut(p).children.retain(|&c| c != id);
        self.remeasure(p);
        Some(p)
    }

    /// Removes the root, whose only child becomes the root; that child's
    /// edge, now leading from nothing, is dropped with its data.
    fn drop_root(&mut self) {
        let old = self.nodes.remove(&self.root).expect("the root exists");
        self.bytes -= old.bytes;
        let [child] = old.children[..] else { unreachable!("the root goes only while it has one child") };
        let c = self.node_mut(child);
        c.parent = None;
        c.edge = Edge::Root;
        c.blobs = Vec::new();
        self.remeasure(child);
        self.root = child;
    }
}

/// The edge of a canvas resize: the strips the new canvas cuts off are
/// copied out (raw, for jobs to compress) before the document changes.
fn resize(doc: &mut Document, width: u32, height: u32, dx: i32, dy: i32, fill: u32) -> (Edge, Vec<Blob>) {
    let (old_w, old_h) = (doc.width(), doc.height());
    let mut blobs = Vec::new();
    let cut = cut_rects(old_w, old_h, width, height, dx, dy)
        .into_iter()
        .map(|rect| {
            blobs.push(Blob::raw(doc.copy_rect(rect)));
            Region { rect, blob: blobs.len() as u32 - 1 }
        })
        .collect();
    doc.resize_canvas(width, height, dx, dy, fill);
    (Edge::Canvas { old_w, old_h, dx, dy, fill, cut }, blobs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{Anchor, Turn};

    const WHITE: u32 = 0xFFFF_FFFF;
    const BLACK: u32 = 0xFF00_0000;

    /// SplitMix64, so the tests need no dependency.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }

        fn below(&mut self, n: u32) -> u32 {
            (self.next() % u64::from(n)) as u32
        }

        /// In `lo..hi`.
        fn range(&mut self, lo: i32, hi: i32) -> i32 {
            lo + self.below((hi - lo) as u32) as i32
        }

        fn percent(&mut self, p: u32) -> bool {
            self.below(100) < p
        }

        /// Mostly a few repeated colours, so that writes often leave a
        /// pixel as it was and fills over fills make uniform deltas.
        fn color(&mut self) -> u32 {
            const PALETTE: [u32; 4] = [WHITE, BLACK, 0xFF80_8080, 0x00FF_0000];
            if self.percent(75) { PALETTE[self.below(4) as usize] } else { self.next() as u32 }
        }

        /// Often partly outside a `w` x `h` image, sometimes covering it.
        fn rect(&mut self, w: u32, h: u32) -> Rect {
            if self.percent(15) {
                return Rect::new(-3, -3, w as i32 + 6, h as i32 + 6);
            }
            Rect::new(
                self.range(-20, w as i32 + 5),
                self.range(-20, h as i32 + 5),
                self.range(0, 90),
                self.range(0, 90),
            )
        }
    }

    /// The reference model's image: plain pixels and naive per-pixel
    /// operations, sharing no code with Document.
    #[derive(Clone, Debug, PartialEq, Eq)]
    struct Img {
        w: u32,
        h: u32,
        px: Vec<u32>,
    }

    impl Img {
        fn of(doc: &Document) -> Img {
            Img { w: doc.width(), h: doc.height(), px: doc.pixels().to_vec() }
        }

        fn from_fn(w: u32, h: u32, f: impl Fn(u32, u32) -> u32) -> Img {
            let px = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| f(x, y)).collect();
            Img { w, h, px }
        }

        fn inside(&self, x: i32, y: i32) -> bool {
            x >= 0 && y >= 0 && (x as u32) < self.w && (y as u32) < self.h
        }

        fn at(&self, x: u32, y: u32) -> u32 {
            self.px[(y * self.w + x) as usize]
        }

        fn set(&mut self, x: i32, y: i32, c: u32) {
            if self.inside(x, y) {
                let i = (y as u32 * self.w + x as u32) as usize;
                self.px[i] = c;
            }
        }

        fn fill(&mut self, r: Rect, c: u32) {
            for y in r.y..r.bottom() {
                for x in r.x..r.right() {
                    self.set(x, y, c);
                }
            }
        }

        fn op(&self, op: ImageOp) -> Img {
            let (w, h) = (self.w, self.h);
            match op {
                ImageOp::Invert => Img::from_fn(w, h, |x, y| match self.at(x, y) {
                    p if p >> 24 == 0 => p,
                    p => p ^ 0x00FF_FFFF,
                }),
                ImageOp::FlipHorizontal => Img::from_fn(w, h, |x, y| self.at(w - 1 - x, y)),
                ImageOp::FlipVertical => Img::from_fn(w, h, |x, y| self.at(x, h - 1 - y)),
                ImageOp::Rotate(Turn::Cw90) => Img::from_fn(h, w, |x, y| self.at(y, h - 1 - x)),
                ImageOp::Rotate(Turn::Ccw90) => Img::from_fn(h, w, |x, y| self.at(w - 1 - y, x)),
                ImageOp::Rotate(Turn::Half) => Img::from_fn(w, h, |x, y| self.at(w - 1 - x, h - 1 - y)),
                ImageOp::ResizeCanvas { width, height, dx, dy, fill } => Img::from_fn(width, height, |x, y| {
                    let (sx, sy) = (x as i32 - dx, y as i32 - dy);
                    if self.inside(sx, sy) { self.at(sx as u32, sy as u32) } else { fill }
                }),
                ImageOp::Crop(r) => {
                    let r = r.intersect(&Rect::new(0, 0, w as i32, h as i32));
                    Img::from_fn(r.w as u32, r.h as u32, |x, y| self.at(x + r.x as u32, y + r.y as u32))
                }
            }
        }

        fn hash(&self) -> u64 {
            let mut h = 0xCBF2_9CE4_8422_2325_u64;
            for v in [self.w, self.h].iter().chain(&self.px) {
                h = (h ^ u64::from(*v)).wrapping_mul(0x0100_0000_01B3);
            }
            h
        }
    }

    /// Panics with the first difference between the document and `img`.
    fn same(doc: &Document, img: &Img, what: &str) {
        assert_eq!((doc.width(), doc.height()), (img.w, img.h), "{what}: size");
        if let Some(i) = doc.pixels().iter().zip(&img.px).position(|(a, b)| a != b) {
            let (x, y) = (i as u32 % img.w, i as u32 / img.w);
            panic!("{what}: pixel ({x}, {y}) is {:08X}, expected {:08X}", doc.pixels()[i], img.px[i]);
        }
    }

    /// jspaint's history navigation ported line for line from
    /// functions.js (`undoable`, `undo`, `redo`, `go_to_history_node`),
    /// with its `undos` and `redos` stacks: the oracle for which node
    /// each move reaches.
    struct JsNav {
        parent: HashMap<NodeId, Option<NodeId>>,
        futures: HashMap<NodeId, Vec<NodeId>>,
        soft: HashMap<NodeId, bool>,
        current: NodeId,
        undos: Vec<NodeId>,
        redos: Vec<NodeId>,
    }

    impl JsNav {
        fn new(root: NodeId) -> Self {
            Self {
                parent: HashMap::from([(root, None)]),
                futures: HashMap::from([(root, Vec::new())]),
                soft: HashMap::from([(root, false)]),
                current: root,
                undos: Vec::new(),
                redos: Vec::new(),
            }
        }

        fn ancestors(&self, mut n: NodeId) -> Vec<NodeId> {
            let mut out = Vec::new();
            while let Some(p) = self.parent[&n] {
                out.push(p);
                n = p;
            }
            out
        }

        fn undoable(&mut self, id: NodeId) {
            self.redos.clear();
            self.undos.push(self.current);
            self.parent.insert(id, Some(self.current));
            self.futures.insert(id, Vec::new());
            self.soft.insert(id, false);
            self.futures.get_mut(&self.current).unwrap().push(id);
            self.current = id;
        }

        fn undo(&mut self) -> Option<NodeId> {
            if self.undos.is_empty() {
                return None;
            }
            self.redos.push(self.current);
            let mut target = self.undos.pop().unwrap();
            while self.soft[&target] && !self.undos.is_empty() {
                self.redos.push(target);
                target = self.undos.pop().unwrap();
            }
            self.go_to(target);
            Some(target)
        }

        fn redo(&mut self) -> Option<NodeId> {
            if self.redos.is_empty() {
                return None;
            }
            self.undos.push(self.current);
            let mut target = self.redos.pop().unwrap();
            while self.soft[&target] && !self.redos.is_empty() {
                self.undos.push(target);
                target = self.redos.pop().unwrap();
            }
            self.go_to(target);
            Some(target)
        }

        fn go_to(&mut self, target: NodeId) {
            let from = self.current;
            self.current = target;
            let mut undos = self.ancestors(target);
            undos.reverse();
            self.undos = undos;
            let old_path: Vec<NodeId> = match self.redos.first() {
                Some(&r) => std::iter::once(r).chain(self.ancestors(r)).collect(),
                None => std::iter::once(from).chain(self.ancestors(from)).collect(),
            };
            self.redos.clear();
            let mut latest = target;
            while !self.futures[&latest].is_empty() {
                let mut futures = self.futures[&latest].clone();
                // Array.prototype.sort is stable: the child on the old
                // path first, the others in their order.
                futures.sort_by_key(|f| !old_path.contains(f));
                latest = futures[0];
                self.redos.insert(0, latest);
            }
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Compression {
        Never,
        /// Everything compressed after every step.
        Eager,
        /// Jobs of random sizes taken, held across steps and finished in
        /// random order.
        Jobs,
    }

    struct Replay {
        rng: Rng,
        /// Compression's own choices, so every mode sees the same
        /// operations.
        crng: Rng,
        mode: Compression,
        doc: Document,
        h: History<u32>,
        /// The model's image: the current state's, or the open
        /// operation's work in progress.
        img: Img,
        snaps: HashMap<NodeId, Img>,
        /// Whether the node's edge is a tile delta, which decides whether
        /// `amend` folds into it.
        tile_edge: HashMap<NodeId, bool>,
        /// `None` under a budget: jspaint never evicts.
        nav: Option<JsNav>,
        /// The budget the run started with.
        budget: Option<usize>,
        /// `None` without a budget, when nothing is evicted.
        shape: Option<Shape>,
        jobs: Vec<CompressJob>,
        meta: u32,
        original: Img,
        hashes: Vec<u64>,
        /// How often each kind of event happened, so a test can show that
        /// the random run reached every path.
        seen: BTreeMap<&'static str, usize>,
    }

    /// The tree as the last check saw it, to check what the next step
    /// evicts against.
    struct Shape {
        parent: BTreeMap<NodeId, Option<NodeId>>,
        current: NodeId,
    }

    /// What a replay produced: the model image's hash after every step,
    /// and the events it went through.
    struct Outcome {
        hashes: Vec<u64>,
        seen: BTreeMap<&'static str, usize>,
    }

    impl Replay {
        fn new(seed: u64, mode: Compression, budget: Option<usize>) -> Self {
            let mut rng = Rng(seed);
            let side = |rng: &mut Rng| {
                if rng.percent(20) { [1, 63, 64, 65, 128][rng.below(5) as usize] } else { 1 + rng.below(150) }
            };
            let (w, h) = (side(&mut rng), side(&mut rng));
            let mut doc = Document::new(w, h, rng.color());
            if rng.percent(50) {
                for _ in 0..rng.below(3000) {
                    let (x, y, c) = (rng.range(0, w as i32), rng.range(0, h as i32), rng.next() as u32);
                    doc.put(x, y, c);
                }
            }
            let mut hist = History::new(&doc, "New", 0);
            if let Some(b) = budget {
                hist.set_budget(b);
            }
            let img = Img::of(&doc);
            let root = hist.root();
            Self {
                rng,
                crng: Rng(seed ^ 0x5555_5555),
                mode,
                doc,
                h: hist,
                snaps: HashMap::from([(root, img.clone())]),
                tile_edge: HashMap::from([(root, false)]),
                nav: budget.is_none().then(|| JsNav::new(root)),
                budget,
                shape: budget.map(|_| Shape { parent: BTreeMap::from([(root, None)]), current: root }),
                jobs: Vec::new(),
                meta: 0,
                original: img.clone(),
                img,
                hashes: Vec::new(),
                seen: BTreeMap::new(),
            }
        }

        fn note(&mut self, what: &'static str) {
            *self.seen.entry(what).or_default() += 1;
        }

        fn run(mut self, steps: usize) -> Outcome {
            self.check();
            for _ in 0..steps {
                match self.rng.below(100) {
                    0..40 => self.pixel_op(),
                    40..52 => self.image_op(),
                    52..56 => self.replace_op(),
                    56..70 => self.undo(),
                    70..81 => self.redo(),
                    81..89 => self.go_to(),
                    89..93 => self.toggle_soft(),
                    _ => self.navigate_while_open(),
                }
                if let Some(base) = self.budget
                    && self.rng.percent(5)
                {
                    self.change_budget(base);
                }
                self.compress();
                self.check();
            }
            self.finish()
        }

        /// Sets the cap to between nothing and twice the run's own, so that
        /// eviction also runs at whatever node the user is on, the root
        /// included, and not only when a node is added.
        fn change_budget(&mut self, base: usize) {
            let b = [0, base / 2, base, base * 2][self.rng.below(4) as usize];
            self.h.set_budget(b);
            self.note("budget changed");
        }

        fn next_meta(&mut self) -> u32 {
            self.meta += 1;
            self.meta
        }

        fn check(&mut self) {
            same(&self.doc, &self.img, "document against the model");
            assert_eq!(self.snaps[&self.h.current()], self.img, "model against its snapshot");
            if let Some(nav) = &self.nav {
                assert_eq!(self.h.current(), nav.current, "jspaint is at another node");
                let expected: Vec<NodeId> = nav.redos.iter().rev().copied().collect();
                assert_eq!(self.h.redo_path(), expected, "jspaint's redo stack differs");
            }
            let sum: usize = self.h.ids().map(|id| self.h.node_bytes(id)).sum();
            assert_eq!(self.h.bytes(), sum, "byte count");
            assert!(self.h.bytes() <= self.h.budget() || self.h.node_count() == 1, "over budget");
            self.check_eviction();
            self.hashes.push(self.img.hash());
            if let Some(&next) = self.h.redo_path().first()
                && next != self.h.children(self.h.current())[0]
            {
                self.note("redo would take a younger child");
            }
        }

        /// Checks the nodes evicted since the last check against the rule
        /// played out naively on the tree as it was: of the leaves other
        /// than the current node, and the root while it is not the current
        /// node and has one child, the oldest goes, as many times as nodes
        /// went. Between two checks at most one node is added, a child of
        /// the node current at the last check, before the history evicts,
        /// and the current node does not move after it. A step and a budget
        /// change can both evict; each choice depends only on the tree as
        /// it stands, so the two together evict what one would.
        fn check_eviction(&mut self) {
            let Some(shape) = &mut self.shape else { return };
            let mut parent = std::mem::take(&mut shape.parent);
            let added: Vec<NodeId> = self.h.ids().filter(|id| !parent.contains_key(id)).collect();
            assert!(added.len() <= 1, "one node added between checks");
            for id in added {
                parent.insert(id, Some(shape.current));
            }
            let gone: Vec<NodeId> = parent.keys().copied().filter(|&id| !self.h.contains(id)).collect();
            let current = self.h.current();
            let mut evicted = Vec::new();
            let mut events = Vec::new();
            while evicted.len() < gone.len() {
                let kids = |n: NodeId| parent.values().filter(|&&p| p == Some(n)).count();
                let root = parent.iter().find_map(|(&id, p)| p.is_none().then_some(id)).unwrap();
                let mut can_go: Vec<NodeId> =
                    parent.keys().copied().filter(|&n| n != current && kids(n) == 0).collect();
                if root != current && kids(root) == 1 {
                    can_go.push(root);
                }
                let next = *can_go.iter().min().expect("a node that can go");
                if next == root {
                    let child = parent.iter().find_map(|(&c, &p)| (p == Some(root)).then_some(c)).unwrap();
                    parent.insert(child, None);
                    events.push(if can_go.len() > 1 { "evicted the root before leaves" } else { "evicted the root" });
                } else {
                    events.push(if root == current {
                        "evicted a leaf, the root being current"
                    } else {
                        "evicted a leaf, the root branching"
                    });
                }
                parent.remove(&next);
                evicted.push(next);
            }
            evicted.sort();
            assert_eq!(evicted, gone, "evicted out of order");
            shape.parent = self.h.ids().map(|id| (id, self.h.parent(id))).collect();
            shape.current = current;
            for what in events {
                self.note(what);
            }
        }

        fn is_ancestor(&self, a: NodeId, d: NodeId) -> bool {
            self.h.ancestors_or_self(d).any(|n| n == a)
        }

        fn created(&mut self, id: NodeId, tile_edge: bool, meta: u32) {
            assert!(!self.snaps.contains_key(&id), "ids are never reused");
            assert_eq!(self.h.current(), id);
            assert_eq!(*self.h.meta(id), meta);
            assert_eq!(self.h.size(id), (self.img.w, self.img.h));
            self.snaps.insert(id, self.img.clone());
            self.tile_edge.insert(id, tile_edge);
            if let Some(nav) = &mut self.nav {
                nav.undoable(id);
            }
        }

        fn writes(&mut self) {
            let (w, h) = (self.img.w as i32, self.img.h as i32);
            let (rng, doc, img) = (&mut self.rng, &mut self.doc, &mut self.img);
            for _ in 0..1 + rng.below(24) {
                match rng.below(100) {
                    0..30 => {
                        let (x, y, c) = (rng.range(-2, w + 2), rng.range(-2, h + 2), rng.color());
                        doc.put(x, y, c);
                        img.set(x, y, c);
                    }
                    30..42 => {
                        // Rewrites a pixel with its own value.
                        let (x, y) = (rng.range(0, w), rng.range(0, h));
                        doc.put(x, y, img.at(x as u32, y as u32));
                    }
                    42..62 => {
                        let (r, c) = (rng.rect(img.w, img.h), rng.color());
                        doc.fill_rect(r, c);
                        img.fill(r, c);
                    }
                    62..76 => {
                        let (y, x0, x1, c) =
                            (rng.range(-2, h + 2), rng.range(-30, w), rng.range(-5, w + 30), rng.color());
                        doc.hline(y, x0, x1, c);
                        img.fill(Rect::new(x0, y, x1 - x0, 1), c);
                    }
                    76..92 => {
                        let (y, x0, x1) = (rng.range(-2, h + 2), rng.range(-30, w), rng.range(-5, w + 30));
                        let k = rng.next() as u32;
                        if let Some((a, px)) = doc.span_mut(y, x0, x1) {
                            for (i, p) in px.iter_mut().enumerate() {
                                *p = p.wrapping_add(k) ^ (a as u32 + i as u32);
                            }
                        }
                        for x in x0.max(0)..x1.min(w) {
                            if img.inside(x, y) {
                                let v = img.at(x as u32, y as u32);
                                img.set(x, y, v.wrapping_add(k) ^ x as u32);
                            }
                        }
                    }
                    92..95 => {
                        doc.invert();
                        *img = img.op(ImageOp::Invert);
                    }
                    95..97 => {
                        doc.flip_horizontal();
                        *img = img.op(ImageOp::FlipHorizontal);
                    }
                    97..99 => {
                        doc.flip_vertical();
                        *img = img.op(ImageOp::FlipVertical);
                    }
                    _ => {
                        doc.rotate(Turn::Half);
                        *img = img.op(ImageOp::Rotate(Turn::Half));
                    }
                }
            }
        }

        fn pixel_op(&mut self) {
            let before = self.img.clone();
            self.h.begin(&mut self.doc);
            self.writes();
            same(&self.doc, &self.img, "writes in an open operation");
            match self.rng.below(100) {
                0..72 => {
                    let meta = self.next_meta();
                    let id = self.h.commit(&mut self.doc, "Pixels", meta);
                    self.created(id, true, meta);
                    self.note("commit");
                }
                72..86 => {
                    let cur = self.h.current();
                    let folds = self.h.parent(cur).is_some() && self.h.children(cur).is_empty() && self.tile_edge[&cur];
                    let meta = self.next_meta();
                    let id = self.h.amend(&mut self.doc, "Amended", meta);
                    if folds {
                        assert_eq!(id, cur, "amend folds into the current node");
                        assert_eq!((self.h.name(id), *self.h.meta(id)), ("Amended", meta));
                        self.snaps.insert(id, self.img.clone());
                        self.note("amend folded");
                    } else {
                        self.created(id, true, meta);
                        self.note("amend committed");
                    }
                }
                _ => {
                    assert!(self.h.cancel(&mut self.doc));
                    assert!(!self.doc.is_recording() && !self.h.is_open());
                    self.img = before;
                    self.note("cancel");
                }
            }
        }

        fn random_op(&mut self) -> ImageOp {
            const ANCHORS: [Anchor; 9] = [
                Anchor::TopLeft,
                Anchor::Top,
                Anchor::TopRight,
                Anchor::Left,
                Anchor::Center,
                Anchor::Right,
                Anchor::BottomLeft,
                Anchor::Bottom,
                Anchor::BottomRight,
            ];
            let (w, h) = (self.img.w, self.img.h);
            let rng = &mut self.rng;
            match rng.below(9) {
                0 => ImageOp::Invert,
                1 => ImageOp::FlipHorizontal,
                2 => ImageOp::FlipVertical,
                3 => ImageOp::Rotate([Turn::Cw90, Turn::Half, Turn::Ccw90][rng.below(3) as usize]),
                4..=6 => {
                    let (nw, nh) = (1 + rng.below(150), 1 + rng.below(150));
                    let (dx, dy) = if rng.percent(50) {
                        ANCHORS[rng.below(9) as usize].offset(w, h, nw, nh)
                    } else {
                        // Sometimes so far that nothing of the image stays.
                        (rng.range(-(w as i32) - 2, nw as i32 + 2), rng.range(-(h as i32) - 2, nh as i32 + 2))
                    };
                    ImageOp::ResizeCanvas { width: nw, height: nh, dx, dy, fill: rng.color() }
                }
                _ => {
                    let r = Rect::new(
                        rng.range(-10, w as i32),
                        rng.range(-10, h as i32),
                        rng.range(1, w as i32 + 20),
                        rng.range(1, h as i32 + 20),
                    );
                    let whole = Rect::new(0, 0, w as i32, h as i32);
                    ImageOp::Crop(if r.intersect(&whole).is_empty() { whole } else { r })
                }
            }
        }

        fn image_op(&mut self) {
            let op = self.random_op();
            self.note(match op {
                ImageOp::Invert | ImageOp::FlipHorizontal | ImageOp::FlipVertical => "invert or flip",
                ImageOp::Rotate(Turn::Half) => "half turn",
                ImageOp::Rotate(_) => "quarter turn",
                ImageOp::ResizeCanvas { width, height, dx, dy, .. } => {
                    if cut_rects(self.img.w, self.img.h, width, height, dx, dy)
                        == [Rect::new(0, 0, self.img.w as i32, self.img.h as i32)]
                    {
                        "resize keeping nothing"
                    } else {
                        "resize"
                    }
                }
                ImageOp::Crop(_) => "crop",
            });
            let meta = self.next_meta();
            let id = self.h.apply(&mut self.doc, op, "Image", meta);
            self.img = self.img.op(op);
            self.created(id, false, meta);
        }

        fn replace_op(&mut self) {
            let same_size = self.rng.percent(50);
            let (w, h) =
                if same_size { (self.img.w, self.img.h) } else { (1 + self.rng.below(150), 1 + self.rng.below(150)) };
            let mut img = if same_size { self.img.clone() } else { Img::from_fn(w, h, |_, _| WHITE) };
            for _ in 0..self.rng.below(6) {
                let (r, c) = (self.rng.rect(w, h), self.rng.color());
                img.fill(r, c);
            }
            for _ in 0..self.rng.below(200) {
                let (x, y, c) = (self.rng.range(0, w as i32), self.rng.range(0, h as i32), self.rng.next() as u32);
                img.set(x, y, c);
            }
            let meta = self.next_meta();
            let id = self.h.replace(&mut self.doc, w, h, img.px.clone(), "Replace", meta);
            self.img = img;
            self.created(id, same_size, meta);
            self.note(if same_size { "replace, same size" } else { "replace, other size" });
        }

        fn arrive(&mut self, moved: Moved, before: (u32, u32)) {
            self.img = self.snaps[&self.h.current()].clone();
            assert_eq!(moved.resized, before != (self.img.w, self.img.h));
        }

        fn undo(&mut self) {
            let before = (self.img.w, self.img.h);
            let parent = self.h.parent(self.h.current());
            let moved = self.h.undo(&mut self.doc);
            if let Some(nav) = &mut self.nav {
                assert_eq!(moved.is_some(), nav.undo().is_some());
            }
            match moved {
                Some(m) => {
                    self.arrive(m, before);
                    self.note(if parent == Some(self.h.current()) { "undo" } else { "undo past soft nodes" });
                }
                None => self.note("undo at the root"),
            }
        }

        fn redo(&mut self) {
            let before = (self.img.w, self.img.h);
            let next = self.h.redo_path().first().copied();
            let moved = self.h.redo(&mut self.doc);
            if let Some(nav) = &mut self.nav {
                assert_eq!(moved.is_some(), nav.redo().is_some());
            }
            match moved {
                Some(m) => {
                    self.arrive(m, before);
                    self.note(if next == Some(self.h.current()) { "redo" } else { "redo past soft nodes" });
                }
                None => self.note("redo at the end"),
            }
        }

        fn go_to(&mut self) {
            let ids: Vec<NodeId> = self.h.ids().collect();
            let target = ids[self.rng.below(ids.len() as u32) as usize];
            let from = self.h.current();
            if !self.is_ancestor(target, from) && !self.is_ancestor(from, target) {
                self.note("go_to across branches");
            }
            let before = (self.img.w, self.img.h);
            let moved = self.h.go_to(&mut self.doc, target).expect("a live node");
            if let Some(nav) = &mut self.nav {
                nav.go_to(target);
            }
            assert_eq!(self.h.current(), target);
            self.arrive(moved, before);
        }

        fn toggle_soft(&mut self) {
            let ids: Vec<NodeId> = self.h.ids().collect();
            let id = ids[self.rng.below(ids.len() as u32) as usize];
            let soft = !self.h.is_soft(id);
            self.h.set_soft(id, soft);
            if let Some(nav) = &mut self.nav {
                nav.soft.insert(id, soft);
            }
        }

        /// Undo, redo or go_to with an operation open: a move cancels it
        /// first; with nothing to undo or redo it stays open.
        fn navigate_while_open(&mut self) {
            let before = self.img.clone();
            self.h.begin(&mut self.doc);
            self.writes();
            match self.rng.below(3) {
                0 => self.undo(),
                1 => self.redo(),
                _ => self.go_to(),
            }
            if !self.h.is_open() {
                self.note("a move cancelled the open operation");
            } else {
                self.note("an operation left open by a move with nowhere to go");
                same(&self.doc, &self.img, "an operation left open");
                if self.rng.percent(50) {
                    let meta = self.next_meta();
                    let id = self.h.commit(&mut self.doc, "Pixels", meta);
                    self.created(id, true, meta);
                } else {
                    self.h.cancel(&mut self.doc);
                    self.img = before;
                }
            }
        }

        fn compress(&mut self) {
            match self.mode {
                Compression::Never => {}
                Compression::Eager => self.h.compress_all(),
                Compression::Jobs => {
                    if self.crng.percent(40) {
                        let max = [1, 16 << 10, 64 << 10, usize::MAX][self.crng.below(4) as usize];
                        if let Some(job) = self.h.take_compress_job(max) {
                            self.jobs.push(job);
                        }
                    }
                    if !self.jobs.is_empty() && self.crng.percent(40) {
                        let job = self.jobs.swap_remove(self.crng.below(self.jobs.len() as u32) as usize);
                        self.h.finish_compress_job(job.run());
                        if !self.jobs.is_empty() {
                            self.note("a job finished while others were out");
                        }
                    }
                }
            }
        }

        /// Visits every node, then undoes everything back to the root and
        /// redoes everything to the last state.
        fn finish(mut self) -> Outcome {
            for job in std::mem::take(&mut self.jobs) {
                self.h.finish_compress_job(job.run());
            }
            // A last operation, so that the final state is a leaf, which
            // redo comes back to.
            self.h.begin(&mut self.doc);
            let c = !self.img.at(0, 0);
            self.doc.put(0, 0, c);
            self.img.set(0, 0, c);
            let meta = self.next_meta();
            let last = self.h.commit(&mut self.doc, "Last", meta);
            self.created(last, true, meta);
            self.compress();
            self.check();
            let ids: Vec<NodeId> = self.h.ids().collect();
            for &id in &ids {
                let node = &self.h.nodes[&id];
                let (uniform, raw) = if let Edge::Tiles(_) = node.edge { tile_kinds(&self.h, id) } else { (0, 0) };
                let tally = [
                    ("branch points", usize::from(node.children.len() > 1)),
                    ("lz4 blobs", node.blobs.iter().filter(|b| matches!(b, Blob::Lz4 { .. })).count()),
                    ("tiles stored as one value", uniform),
                    ("tiles stored as blobs", raw),
                ];
                for (what, n) in tally {
                    *self.seen.entry(what).or_default() += n;
                }
            }
            let evicted = self.snaps.keys().filter(|&&id| !self.h.contains(id)).count();
            *self.seen.entry("evicted nodes").or_default() += evicted;
            for id in ids {
                self.h.go_to(&mut self.doc, id).unwrap();
                same(&self.doc, &self.snaps[&id], "a node visited with go_to");
            }
            self.h.go_to(&mut self.doc, last).unwrap();
            if let Some(nav) = &mut self.nav {
                nav.go_to(last);
            }
            self.img = self.snaps[&last].clone();
            let last_img = self.img.clone();
            while self.h.can_undo() {
                self.undo();
                self.check();
            }
            assert_eq!(self.h.current(), self.h.root());
            if self.nav.is_some() {
                same(&self.doc, &self.original, "undo all the way");
            }
            while self.h.can_redo() {
                self.redo();
                self.check();
            }
            assert_eq!(self.h.current(), last);
            same(&self.doc, &last_img, "redo all the way");
            Outcome { hashes: self.hashes, seen: self.seen }
        }
    }

    fn replay(seed: u64, steps: usize, mode: Compression, budget: Option<usize>) -> Outcome {
        Replay::new(seed, mode, budget).run(steps)
    }

    /// Adds up the events of several replays, prints them (seen with
    /// `--nocapture`) and checks that each of `expected` happened.
    fn assert_seen(outcomes: &[Outcome], expected: &[&str]) {
        let mut all: BTreeMap<&str, usize> = BTreeMap::new();
        for o in outcomes {
            for (&k, &n) in &o.seen {
                *all.entry(k).or_default() += n;
            }
        }
        println!("{all:#?}");
        for e in expected {
            assert!(all.get(e).is_some_and(|&n| n > 0), "the replays never reached: {e}");
        }
    }

    #[test]
    fn random_replay_matches_the_model() {
        let mut outcomes = Vec::new();
        for seed in 0..16 {
            for mode in [Compression::Never, Compression::Eager, Compression::Jobs] {
                outcomes.push(replay(seed, 400, mode, None));
            }
        }
        assert_seen(
            &outcomes,
            &[
                "commit",
                "amend folded",
                "amend committed",
                "cancel",
                "invert or flip",
                "half turn",
                "quarter turn",
                "resize",
                "resize keeping nothing",
                "crop",
                "replace, same size",
                "replace, other size",
                "undo",
                "undo past soft nodes",
                "undo at the root",
                "redo",
                "redo past soft nodes",
                "redo at the end",
                "redo would take a younger child",
                "go_to across branches",
                "a move cancelled the open operation",
                "an operation left open by a move with nowhere to go",
                "a job finished while others were out",
                "branch points",
                "lz4 blobs",
                "tiles stored as one value",
                "tiles stored as blobs",
            ],
        );
    }

    #[test]
    fn compressed_and_uncompressed_give_identical_documents() {
        for seed in 100..106 {
            let plain = replay(seed, 300, Compression::Never, None).hashes;
            assert_eq!(plain, replay(seed, 300, Compression::Eager, None).hashes);
            assert_eq!(plain, replay(seed, 300, Compression::Jobs, None).hashes);
        }
    }

    #[test]
    fn random_replay_under_small_budgets() {
        let mut outcomes = Vec::new();
        for (seed, budget) in [(200, 0), (201, 8 << 10), (202, 32 << 10), (203, 128 << 10), (204, 512 << 10)] {
            outcomes.push(replay(seed, 300, Compression::Jobs, Some(budget)));
            outcomes.push(replay(seed, 300, Compression::Eager, Some(budget)));
        }
        assert_seen(
            &outcomes,
            &[
                "evicted nodes",
                "evicted the root",
                "evicted the root before leaves",
                "evicted a leaf, the root being current",
                "evicted a leaf, the root branching",
                "branch points",
                "undo",
                "redo",
            ],
        );
    }

    #[test]
    #[ignore = "long: cargo test --release -p paint-core -- --ignored long_random_replay"]
    fn long_random_replay() {
        for seed in 1000..1200 {
            for mode in [Compression::Never, Compression::Eager, Compression::Jobs] {
                replay(seed, 1500, mode, None);
            }
            replay(seed, 1500, Compression::Jobs, Some((seed as usize % 7) << 14));
        }
    }

    /// Counts a node's tile deltas: (stored as one value, stored as a blob).
    fn tile_kinds<M>(h: &History<M>, id: NodeId) -> (usize, usize) {
        let Edge::Tiles(tiles) = &h.nodes[&id].edge else { panic!("not a pixel operation") };
        let uniform = tiles.iter().filter(|t| matches!(t.data, TileData::Uniform(_))).count();
        (uniform, tiles.len() - uniform)
    }

    #[test]
    fn zero_tiles_are_dropped_and_uniform_tiles_kept_as_one_value() {
        let mut doc = Document::new(256, 100, WHITE);
        let mut h = History::new(&doc, "New", ());
        let before = Img::of(&doc);
        h.begin(&mut doc);
        doc.fill_rect(Rect::new(0, 0, 64, 64), BLACK); // tile 0: uniform
        doc.put(70, 5, WHITE); // tile 1: written with its own value
        doc.put(130, 5, BLACK); // tile 2: one pixel
        doc.fill_rect(Rect::new(192, 64, 64, 36), BLACK); // tile 7, an edge tile: uniform
        doc.put(10, 70, BLACK);
        doc.put(10, 70, WHITE); // tile 4: changed and changed back
        let id = h.commit(&mut doc, "Mixed", ());
        let after = Img::of(&doc);
        assert_eq!(tile_kinds(&h, id), (2, 1));
        assert_eq!(h.nodes[&id].blobs.len(), 1);
        let raw = h.node_bytes(id);
        assert!(raw > 64 * 64 * 4, "one raw tile: {raw}");
        assert_eq!(h.pending_compression(), 64 * 64 * 4);
        h.compress_all();
        assert_eq!(h.pending_compression(), 0);
        assert!(matches!(h.nodes[&id].blobs[0], Blob::Lz4 { .. }));
        let packed = h.node_bytes(id);
        assert!(packed < raw - 60 * 64 * 4, "a one-pixel tile compresses: {packed}");
        h.undo(&mut doc).unwrap();
        same(&doc, &before, "undo");
        h.redo(&mut doc).unwrap();
        same(&doc, &after, "redo");

        // A fill of the whole uniform image stores no pixels at all, and a
        // fill with the colour already there stores no tiles.
        h.begin(&mut doc);
        doc.fill_rect(Rect::new(0, 0, 256, 100), 0xFF12_3456);
        let id = h.commit(&mut doc, "Fill", ());
        let (uniform, raw) = tile_kinds(&h, id);
        assert_eq!(raw, 1, "only the tile that held the one black pixel differs per pixel");
        assert_eq!(uniform, 7);
        h.begin(&mut doc);
        doc.fill_rect(Rect::new(0, 0, 256, 100), 0xFF12_3456);
        let id = h.commit(&mut doc, "Fill again", ());
        assert_eq!(tile_kinds(&h, id), (0, 0));
        assert!(h.nodes[&id].blobs.is_empty());
    }

    #[test]
    fn a_change_over_many_tiles_undoes_and_redoes_exactly() {
        // 11 x 9 tiles, enough for `diff` to work on several threads:
        // some tiles unchanged, some changed to one colour, some to many.
        let (w, h) = (700u32, 520u32);
        let mut doc = Document::new(w, h, WHITE);
        for y in 0..h as i32 {
            for x in (y % 7..w as i32).step_by(7) {
                doc.put(x, y, 0xFF00_0000 | (x * 31 + y) as u32);
            }
        }
        let before = doc.pixels().to_vec();
        let mut hist = History::new(&doc, "New", ());
        hist.begin(&mut doc);
        for y in 0..h as i32 {
            let c = if y < 200 { BLACK } else { 0xFF00_0000 | (y as u32 * 0x0101) };
            doc.hline(y, 64, w as i32, c);
        }
        hist.commit(&mut doc, "Fill", ());
        let after = doc.pixels().to_vec();
        hist.undo(&mut doc).unwrap();
        assert!(doc.pixels() == &before[..], "undo");
        hist.redo(&mut doc).unwrap();
        assert!(doc.pixels() == &after[..], "redo");
    }

    #[test]
    fn undo_and_redo_mark_what_they_change_dirty() {
        let mut doc = Document::new(300, 300, WHITE);
        let mut h = History::new(&doc, "New", ());
        h.begin(&mut doc);
        doc.put(70, 5, BLACK);
        doc.put(200, 250, BLACK);
        h.commit(&mut doc, "Pencil", ());
        doc.take_dirty();
        let both = vec![Rect::new(64, 0, 64, 64), Rect::new(192, 192, 64, 64)];
        assert_eq!(h.undo(&mut doc), Some(Moved { edges: 1, resized: false }));
        assert_eq!(doc.take_dirty(), both);
        h.redo(&mut doc).unwrap();
        assert_eq!(doc.take_dirty(), both);

        let full: Vec<Rect> = (0..5).map(|ty| Rect::new(0, ty * 64, 300, 64.min(300 - ty * 64))).collect();
        h.apply(&mut doc, ImageOp::FlipHorizontal, "Flip", ());
        doc.take_dirty();
        h.undo(&mut doc).unwrap();
        assert_eq!(doc.take_dirty(), full);

        h.apply(&mut doc, ImageOp::ResizeCanvas { width: 100, height: 40, dx: -10, dy: -10, fill: 0 }, "Resize", ());
        let epoch = doc.size_epoch();
        doc.take_dirty();
        assert_eq!(h.undo(&mut doc), Some(Moved { edges: 1, resized: true }));
        assert_eq!(doc.size_epoch(), epoch + 1);
        assert_eq!(doc.take_dirty(), full);
        assert_eq!(h.redo(&mut doc), Some(Moved { edges: 1, resized: true }));
        assert_eq!(doc.take_dirty(), vec![Rect::new(0, 0, 100, 40)]);
    }

    #[test]
    fn cancel_restores_exactly() {
        let mut doc = Document::new(150, 90, WHITE);
        let mut rng = Rng(3);
        for _ in 0..2000 {
            let (x, y, c) = (rng.range(0, 150), rng.range(0, 90), rng.next() as u32);
            doc.put(x, y, c);
        }
        let mut h = History::new(&doc, "New", ());
        let before = Img::of(&doc);
        doc.take_dirty();
        h.begin(&mut doc);
        doc.put(3, 3, 1);
        if let Some((_, px)) = doc.span_mut(80, -4, 100) {
            px.iter_mut().for_each(|p| *p = p.rotate_left(7));
        }
        doc.fill_rect(Rect::new(140, 0, 50, 10), 2);
        assert_eq!(doc.get(3, 3), Some(1));
        assert!(h.cancel(&mut doc));
        same(&doc, &before, "cancel");
        // The tiles the operation wrote, and only those, are dirty.
        assert_eq!(
            doc.take_dirty(),
            vec![Rect::new(0, 0, 64, 64), Rect::new(128, 0, 22, 64), Rect::new(0, 64, 128, 26)]
        );
        assert!(!h.cancel(&mut doc), "nothing open");
        assert_eq!((h.node_count(), h.current()), (1, h.root()));

        // A whole-image write inside an operation cancels as well.
        h.begin(&mut doc);
        doc.invert();
        doc.rotate(Turn::Half);
        h.cancel(&mut doc);
        same(&doc, &before, "cancel after invert and rotate");
    }

    /// A few random pixels in tile 0: a raw tile delta.
    fn scribble(h: &mut History, doc: &mut Document, rng: &mut Rng) -> NodeId {
        h.begin(doc);
        for _ in 0..40 {
            let (x, y, c) = (rng.range(0, 64), rng.range(0, 64), rng.next() as u32);
            doc.put(x, y, c);
        }
        h.commit(doc, "Scribble", ())
    }

    #[test]
    fn redo_retraces_the_branch_jspaint_would() {
        let mut doc = Document::new(64, 64, WHITE);
        let mut h = History::new(&doc, "New", ());
        let mut rng = Rng(5);
        let r = h.root();
        let a = scribble(&mut h, &mut doc, &mut rng);
        let b = scribble(&mut h, &mut doc, &mut rng);
        h.undo(&mut doc);
        let c = scribble(&mut h, &mut doc, &mut rng);
        assert_eq!(h.children(a), &[b, c], "the old branch is kept");
        // Back from the newer branch: redo returns to it, not to the older.
        h.undo(&mut doc);
        assert_eq!(h.redo_path(), vec![c]);
        h.undo(&mut doc);
        assert_eq!(h.redo_path(), vec![a, c]);
        h.redo(&mut doc);
        h.redo(&mut doc);
        assert_eq!(h.current(), c);
        // Through the History window to the older branch, then back.
        h.go_to(&mut doc, b);
        h.undo(&mut doc);
        assert_eq!(h.redo_path(), vec![b]);
        // From the root, the remembered route leads to b's branch.
        h.go_to(&mut doc, r);
        assert_eq!(h.redo_path(), vec![a, b]);
        // A node whose children are both off the remembered route: the
        // oldest child.
        let d = scribble(&mut h, &mut doc, &mut rng);
        assert_eq!(h.children(r), &[a, d]);
        h.go_to(&mut doc, a);
        assert_eq!(h.redo_path(), vec![b]);
        assert_eq!(h.go_to(&mut doc, NodeId(999)), None);
    }

    #[test]
    fn undo_and_redo_skip_soft_nodes() {
        let mut doc = Document::new(64, 64, WHITE);
        let mut h = History::new(&doc, "New", ());
        let mut rng = Rng(6);
        let r = h.root();
        let a = scribble(&mut h, &mut doc, &mut rng);
        let b = scribble(&mut h, &mut doc, &mut rng);
        let c = scribble(&mut h, &mut doc, &mut rng);
        h.set_soft(b, true);
        h.undo(&mut doc);
        assert_eq!(h.current(), a, "b skipped");
        h.redo(&mut doc);
        assert_eq!(h.current(), c, "b skipped");
        h.set_soft(a, true);
        h.undo(&mut doc);
        assert_eq!(h.current(), r);
        h.set_soft(c, true);
        h.redo(&mut doc);
        assert_eq!(h.current(), c, "redo stops at the end even when it is soft");
        h.set_soft(r, true);
        h.undo(&mut doc);
        assert_eq!(h.current(), r, "undo stops at the root even when it is soft");
    }

    #[test]
    fn amend_folds_into_the_current_node() {
        let mut doc = Document::new(130, 70, WHITE);
        let mut h = History::new(&doc, "New", ());
        let base = Img::of(&doc);
        h.begin(&mut doc);
        doc.fill_rect(Rect::new(0, 0, 64, 64), BLACK); // tile 0: uniform
        doc.fill_rect(Rect::new(64, 0, 6, 10), BLACK); // tile 1: raw
        doc.put(0, 64, BLACK); // tile 3: raw
        let a = h.commit(&mut doc, "Move", ());
        assert_eq!(tile_kinds(&h, a), (1, 2));
        h.compress_all();
        h.begin(&mut doc);
        doc.put(5, 5, 0xFFFF_0000); // tile 0: uniform becomes raw
        doc.fill_rect(Rect::new(64, 0, 6, 10), WHITE); // tile 1: back to the parent's
        doc.fill_rect(Rect::new(0, 64, 64, 6), BLACK); // tile 3: raw becomes uniform
        doc.put(128, 68, 7); // tile 5: new to the node
        let amended = Img::of(&doc);
        assert_eq!(h.amend(&mut doc, "Move", ()), a);
        assert_eq!(h.node_count(), 2);
        assert_eq!(tile_kinds(&h, a), (1, 2));
        let Edge::Tiles(tiles) = &h.nodes[&a].edge else { unreachable!() };
        assert_eq!(tiles.iter().map(|t| t.tile).collect::<Vec<_>>(), vec![0, 3, 5]);
        assert_eq!(h.nodes[&a].blobs.iter().filter(|b| !matches!(b, Blob::Freed)).count(), 2);
        let sum: usize = h.ids().map(|id| h.node_bytes(id)).sum();
        assert_eq!(h.bytes(), sum);
        h.compress_all();
        h.undo(&mut doc);
        same(&doc, &base, "undo of an amended node");
        h.redo(&mut doc);
        same(&doc, &amended, "redo of an amended node");
        // After a whole-image node, or on a node with children, amend
        // commits a new node.
        let i = h.apply(&mut doc, ImageOp::Invert, "Invert", ());
        h.begin(&mut doc);
        doc.put(0, 0, 1);
        let b = h.amend(&mut doc, "Pencil", ());
        assert!(b != a && b != i);
        h.go_to(&mut doc, a);
        h.begin(&mut doc);
        doc.put(0, 0, 2);
        let c = h.amend(&mut doc, "Pencil", ());
        assert_eq!((h.parent(c), h.node_count()), (Some(a), 5));
    }

    #[test]
    fn eviction_goes_oldest_first() {
        let mut doc = Document::new(64, 64, WHITE);
        let mut h = History::new(&doc, "New", ());
        let mut rng = Rng(7);
        let r = h.root();
        let a = scribble(&mut h, &mut doc, &mut rng);
        let at_a = Img::of(&doc);
        let b = scribble(&mut h, &mut doc, &mut rng);
        let c = scribble(&mut h, &mut doc, &mut rng);
        h.undo(&mut doc);
        h.undo(&mut doc);
        // Each `set_budget(bytes - 1)` evicts one node. The first undo step
        // is older than the redo chain just undone.
        h.set_budget(h.bytes() - 1);
        assert!(!h.contains(r), "the oldest undo step goes first");
        assert_eq!((h.root(), h.parent(a), h.redo_path()), (a, None, vec![b, c]));
        assert!(!h.can_undo());
        same(&doc, &at_a, "eviction leaves the document alone");
        // Two more branches off the root, with no cap meanwhile; the
        // current node ends the last.
        h.set_budget(usize::MAX);
        let d = scribble(&mut h, &mut doc, &mut rng);
        h.undo(&mut doc);
        let e = scribble(&mut h, &mut doc, &mut rng);
        let at_e = Img::of(&doc);
        // The root has three children, so leaves go, the oldest first: c,
        // then its parent b, which is older than d.
        h.set_budget(h.bytes() - 1);
        assert!(!h.contains(c) && h.contains(b) && h.contains(d));
        h.set_budget(h.bytes() - 1);
        assert!(!h.contains(b) && h.contains(d));
        h.set_budget(h.bytes() - 1);
        assert!(!h.contains(d) && h.contains(a));
        // With one child left, the root can go again.
        h.set_budget(h.bytes() - 1);
        assert_eq!((h.node_count(), h.root(), h.current()), (1, e, e));
        h.set_budget(0);
        assert_eq!((h.node_count(), h.root(), h.current()), (1, e, e), "the current state stays");
        same(&doc, &at_e, "eviction leaves the document alone");
        let sum: usize = h.ids().map(|id| h.node_bytes(id)).sum();
        assert_eq!(h.bytes(), sum);
    }

    #[test]
    fn metadata_counts_once_and_not_while_in_use() {
        // Metadata stands for 1000 bytes unless its parent holds the same.
        let mut doc = Document::new(10, 10, 0);
        let mut h = History::new(&doc, "New", 0u32);
        h.set_meta_bytes(|&m, parent| if m == 0 || parent == Some(&m) { 0 } else { 1000 });
        let mut step = |h: &mut History<u32>, meta| {
            h.begin(&mut doc);
            h.commit(&mut doc, "Step", meta)
        };
        let (a, b, c) = (step(&mut h, 1), step(&mut h, 1), step(&mut h, 2));
        assert!(h.node_bytes(a) >= 1000 && h.node_bytes(b) < 1000 && h.node_bytes(c) >= 1000);
        // All but the current node's 1000 bytes fits.
        h.set_budget(h.bytes() - 1000);
        assert_eq!(h.node_count(), 4);
        // The root goes, then `a`, whose bytes `b` still holds, then `b`.
        h.set_budget(999);
        assert_eq!((h.root(), h.node_count()), (c, 1));
        assert!(h.node_bytes(c) >= 1000, "the current state stays, whatever it holds");
    }

    #[test]
    fn eviction_shortens_the_redo_chain_from_its_end() {
        let mut doc = Document::new(64, 64, WHITE);
        let mut h = History::new(&doc, "New", ());
        let mut rng = Rng(8);
        let a = scribble(&mut h, &mut doc, &mut rng);
        let b = scribble(&mut h, &mut doc, &mut rng);
        let c = scribble(&mut h, &mut doc, &mut rng);
        h.undo(&mut doc);
        h.undo(&mut doc);
        h.undo(&mut doc);
        // At the root, the current node, only the redo chain can go.
        assert_eq!((h.current(), h.redo_path()), (h.root(), vec![a, b, c]));
        h.set_budget(h.bytes() - 1);
        assert_eq!(h.redo_path(), vec![a, b]);
        h.set_budget(h.bytes() - 1);
        assert_eq!(h.redo_path(), vec![a]);
        h.set_budget(h.bytes() - 1);
        assert!(h.redo_path().is_empty() && !h.can_redo() && h.node_count() == 1);
    }

    #[test]
    fn stale_compression_results_are_dropped() {
        let mut doc = Document::new(64, 64, WHITE);
        let mut h = History::new(&doc, "New", ());
        let mut rng = Rng(9);
        let a = scribble(&mut h, &mut doc, &mut rng);
        let job = h.take_compress_job(usize::MAX).unwrap();
        // The worker runs while the node is amended: its result is for a
        // blob that is no longer there.
        let worker = std::thread::spawn(move || job.run());
        h.begin(&mut doc);
        doc.put(1, 1, 5);
        h.amend(&mut doc, "Scribble", ());
        let amended = Img::of(&doc);
        h.finish_compress_job(worker.join().unwrap());
        assert!(matches!(h.nodes[&a].blobs[0], Blob::Raw(_)), "the stale result was not stored");
        h.compress_all();
        h.undo(&mut doc);
        h.redo(&mut doc);
        same(&doc, &amended, "after a stale result");
        // And a result for an evicted node.
        let b = scribble(&mut h, &mut doc, &mut rng);
        let job = h.take_compress_job(usize::MAX).unwrap();
        h.undo(&mut doc);
        scribble(&mut h, &mut doc, &mut rng);
        while h.contains(b) {
            h.set_budget(h.bytes() - 1);
        }
        h.finish_compress_job(job.run());
        let sum: usize = h.ids().map(|id| h.node_bytes(id)).sum();
        assert_eq!(h.bytes(), sum);
    }

    #[test]
    fn jobs_respect_their_size_limit() {
        let mut doc = Document::new(256, 256, WHITE);
        let mut h = History::new(&doc, "New", ());
        let mut rng = Rng(10);
        h.begin(&mut doc);
        for _ in 0..2000 {
            let (x, y, c) = (rng.range(0, 256), rng.range(0, 256), rng.next() as u32);
            doc.put(x, y, c);
        }
        h.commit(&mut doc, "Noise", ());
        let tile = 64 * 64 * 4;
        assert_eq!(h.pending_compression(), 16 * tile);
        let job = h.take_compress_job(3 * tile + 1).unwrap();
        assert_eq!(job.bytes(), 3 * tile);
        let one = h.take_compress_job(0).unwrap();
        assert_eq!(one.bytes(), tile, "a job holds at least one blob");
        assert_eq!(h.pending_compression(), 12 * tile);
    }

    #[test]
    #[ignore = "measurement, release build: cargo test --release -p paint-core -- --ignored --nocapture measure"]
    fn measure_large_document() {
        use std::time::Instant;
        let ms = |t: Instant| t.elapsed().as_secs_f64() * 1000.0;
        let mut doc = Document::new(10_000, 10_000, WHITE);
        let mut h = History::new(&doc, "New", ());

        h.begin(&mut doc);
        for i in 0..1000 {
            doc.put(5013 + i, 5037 + i, BLACK);
        }
        let t = Instant::now();
        let id = h.commit(&mut doc, "Pencil", ());
        let commit = ms(t);
        let raw = h.node_bytes(id);
        let pending = h.pending_compression();
        let t = Instant::now();
        h.compress_all();
        let compress = ms(t);
        println!(
            "1000-px diagonal pencil line: {:?} tiles (uniform, raw); commit {commit:.3} ms; stored {raw} B raw \
             ({pending} B of pixels), {} B compressed; compression {compress:.3} ms on one thread",
            tile_kinds(&h, id),
            h.node_bytes(id)
        );
        let t = Instant::now();
        h.undo(&mut doc);
        let undo = ms(t);
        let t = Instant::now();
        h.redo(&mut doc);
        println!("  undo {undo:.3} ms, redo {:.3} ms", ms(t));

        let mut plain = Document::new(10_000, 10_000, WHITE);
        let t = Instant::now();
        plain.fill_rect(plain.bounds(), 0xFFFF_0000);
        println!("full fill of 10000x10000 with no operation open: {:.1} ms", ms(t));
        drop(plain);
        h.begin(&mut doc);
        let t = Instant::now();
        doc.fill_rect(doc.bounds(), 0xFFFF_0000);
        let fill = ms(t);
        let t = Instant::now();
        let id = h.commit(&mut doc, "Fill", ());
        let commit = ms(t);
        println!(
            "full fill of 10000x10000: fill with copy-on-first-write {fill:.1} ms; commit {commit:.1} ms; \
             {:?} tiles (uniform, raw); stored {} B; {} B to compress",
            tile_kinds(&h, id),
            h.node_bytes(id),
            h.pending_compression()
        );
        let t = Instant::now();
        h.undo(&mut doc);
        let undo = ms(t);
        let t = Instant::now();
        h.redo(&mut doc);
        println!("  undo {undo:.1} ms, redo {:.1} ms", ms(t));

        // A dense scatter of random pixels over 2000x2000: a delta LZ4 can
        // do little with, for compression throughput.
        let mut rng = Rng(11);
        h.begin(&mut doc);
        for y in 0..2000 {
            if let Some((_, px)) = doc.span_mut(y, 0, 2000) {
                for p in px.iter_mut() {
                    if rng.percent(10) {
                        *p = rng.next() as u32;
                    }
                }
            }
        }
        let t = Instant::now();
        let id = h.commit(&mut doc, "Spray", ());
        let commit = ms(t);
        let pending = h.pending_compression();
        let t = Instant::now();
        h.compress_all();
        let compress = ms(t);
        println!(
            "10% random pixels over 2000x2000: commit {commit:.1} ms; {pending} B raw, {} B compressed; \
             compression {compress:.1} ms ({:.0} MB/s)",
            h.node_bytes(id),
            pending as f64 / compress / 1000.0
        );
        let t = Instant::now();
        h.undo(&mut doc);
        let undo = ms(t);
        let t = Instant::now();
        h.redo(&mut doc);
        println!("  undo {undo:.1} ms, redo {:.1} ms, each decompressing it", ms(t));

        let t = Instant::now();
        let id = h.apply(&mut doc, ImageOp::Crop(Rect::new(500, 500, 9000, 9000)), "Crop", ());
        let apply = ms(t);
        let pending = h.pending_compression();
        let t = Instant::now();
        h.compress_all();
        let compress = ms(t);
        println!(
            "crop to 9000x9000: apply {apply:.1} ms; {pending} B of strips raw, {} B compressed; compression \
             {compress:.1} ms ({:.0} MB/s)",
            h.node_bytes(id),
            pending as f64 / compress / 1000.0
        );
        let t = Instant::now();
        h.undo(&mut doc);
        println!("  undo {:.1} ms", ms(t));

        let t = Instant::now();
        h.apply(&mut doc, ImageOp::Rotate(Turn::Cw90), "Rotate", ());
        println!("rotate 90 of 10000x10000: {:.1} ms, stores {} B", ms(t), h.node_bytes(h.current()));
        println!("history holds {} B in {} nodes", h.bytes(), h.node_count());
    }
}
