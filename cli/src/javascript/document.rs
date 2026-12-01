//! The script DOM: a mutable tree of handles that scripts edit through the
//! adapter in `dom.js`. Layout reads it back as `Node` trees on commit.
//!
//! Handles are indices that stay valid for the document's life, so a script
//! that keeps a detached element sees the same object again. Nodes are never
//! freed; the arena is bounded instead.

use apollo_engine::{
    Node,
    layout::{
        Rect,
        query::{Link, Query},
    },
};
use std::collections::HashMap;

pub const DOCUMENT: u32 = 0;
const MAX_NODES: usize = 400_000;
const MAX_NAME: usize = 64;
const MAX_ATTRIBUTES: usize = 128;
const MAX_VALUE: usize = 64 * 1024;
pub const MAX_TEXT: usize = 1024 * 1024;
/// Text returned to scripts at once by `textContent` and `innerHTML`.
const MAX_READ: usize = 4 * 1024 * 1024;

const VOID: [&str; 14] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track",
    "wbr", "param",
];

enum Data {
    Document,
    Element {
        name: String,
        attrs: Vec<(String, String)>,
    },
    Text(String),
}

struct Slot {
    data: Data,
    parent: Option<u32>,
    children: Vec<u32>,
}

/// Largest CSS a script may install through CSSOM, per sheet.
const MAX_SHEET: usize = 2 * 1024 * 1024;

pub(super) struct Document {
    slots: Vec<Slot>,
    /// Set when the tree the layout sees changed since the last commit.
    changed: bool,
    /// Bumped on every change, connected or not, for geometry staleness.
    generation: u64,
    /// Element handles in the order of the last committed `Node` tree.
    order: Vec<u32>,
    /// Element boxes, and whether each stays fixed to the viewport.
    geometry: HashMap<u32, (Rect, bool)>,
    geometry_generation: u64,
    /// How far the page is scrolled, which moves fixed boxes on the page.
    scroll: i32,
    /// `<canvas>` elements with a drawing surface, exported to layout with
    /// an internal attribute that names their bitmap.
    canvases: std::collections::HashSet<u32>,
    /// CSS of `<style>` elements whose rules scripts edited through CSSOM,
    /// exported in place of their text.
    sheets: HashMap<u32, String>,
    /// Constructed sheets in `document.adoptedStyleSheets`, exported as a
    /// last stylesheet.
    adopted: String,
    /// Current form control values written via JS properties or user input,
    /// separate from HTML `value` attributes so `defaultValue` stays intact.
    values: HashMap<u32, String>,
}

impl Document {
    pub fn new(nodes: &[Node]) -> Self {
        let mut document = Self {
            slots: vec![Slot {
                data: Data::Document,
                parent: None,
                children: Vec::new(),
            }],
            changed: false,
            canvases: std::collections::HashSet::new(),
            sheets: HashMap::new(),
            adopted: String::new(),
            values: HashMap::new(),
            generation: 0,
            order: Vec::new(),
            geometry: HashMap::new(),
            geometry_generation: u64::MAX,
            scroll: 0,
        };
        for node in nodes {
            if let Some(child) = document.import(node) {
                document.slots[child as usize].parent = Some(DOCUMENT);
                document.slots[DOCUMENT as usize].children.push(child);
            }
        }
        // Import allocates in document order, so the elements of `nodes` are
        // the element handles in increasing order.
        document.order = (1..document.slots.len() as u32)
            .filter(|&handle| document.kind(handle) == 1)
            .collect();
        document
    }

    /// The image key layout would use for an `<img>`.
    pub fn image_key(&self, handle: u32) -> Option<String> {
        apollo_engine::layout::assets::image_source(self.attrs(handle)?).map(str::to_owned)
    }

    fn import(&mut self, node: &Node) -> Option<u32> {
        let handle = self.allocate(match node {
            Node::Text(text) => Data::Text(text.clone()),
            Node::Element { name, attrs, .. } => Data::Element {
                name: name.clone(),
                attrs: attrs.clone(),
            },
        })?;
        if let Node::Element { children, .. } = node {
            for child in children {
                if let Some(child) = self.import(child) {
                    self.slots[child as usize].parent = Some(handle);
                    self.slots[handle as usize].children.push(child);
                }
            }
        }
        Some(handle)
    }

    fn allocate(&mut self, data: Data) -> Option<u32> {
        if self.slots.len() >= MAX_NODES {
            return None;
        }
        self.slots.push(Slot {
            data,
            parent: None,
            children: Vec::new(),
        });
        Some((self.slots.len() - 1) as u32)
    }

    fn slot(&self, handle: u32) -> Option<&Slot> {
        self.slots.get(handle as usize)
    }

    /// Writes the connected tree back for layout, if it changed.
    pub fn commit(&mut self, nodes: &mut Vec<Node>) -> bool {
        if !self.changed {
            return false;
        }
        *nodes = self.snapshot();
        self.changed = false;
        true
    }

    pub fn snapshot(&mut self) -> Vec<Node> {
        let mut order = Vec::new();
        let mut nodes = self.export_children(DOCUMENT, &mut order);
        self.order = order;
        // After `order` is taken, so element handles still line up with it.
        if !self.adopted.is_empty() {
            nodes.push(Node::Text(String::new()));
            nodes.push(Node::Element {
                name: "style".into(),
                attrs: Vec::new(),
                children: vec![Node::Text(self.adopted.clone())],
            });
        }
        nodes
    }

    /// Replaces the CSS layout sees for a `<style>` element.
    pub fn set_sheet(&mut self, handle: u32, css: String) -> bool {
        if self.name(handle).as_deref() != Some("style") || css.len() > MAX_SHEET {
            return false;
        }
        self.sheets.insert(handle, css);
        self.touch(handle);
        true
    }

    /// Sets the CSS of the constructed sheets the document adopted.
    pub fn set_adopted(&mut self, css: String) -> bool {
        if css.len() > MAX_SHEET {
            return false;
        }
        if self.adopted != css {
            self.adopted = css;
            self.generation += 1;
            self.changed = true;
        }
        true
    }

    /// Sets the live value of a form control without mutating its HTML attribute.
    pub fn set_value(&mut self, handle: u32, value: String) -> bool {
        if self.kind(handle) != 1 || value.len() > MAX_VALUE {
            return false;
        }
        if self.values.get(&handle).is_some_and(|old| old == &value) {
            return true;
        }
        self.values.insert(handle, value);
        self.touch(handle);
        true
    }

    /// Clears a form control's dirty value so it falls back to its HTML attribute.
    pub fn clear_value(&mut self, handle: u32) {
        if self.values.remove(&handle).is_some() {
            self.touch(handle);
        }
    }

    fn export_children(&self, handle: u32, order: &mut Vec<u32>) -> Vec<Node> {
        let Some(slot) = self.slot(handle) else {
            return Vec::new();
        };
        slot.children
            .iter()
            .filter_map(|&child| self.export(child, order))
            .collect()
    }

    fn export(&self, handle: u32, order: &mut Vec<u32>) -> Option<Node> {
        match &self.slot(handle)?.data {
            Data::Text(text) => Some(Node::Text(text.clone())),
            Data::Element { name, attrs } => {
                order.push(handle);
                let mut attrs = attrs.clone();
                if self.canvases.contains(&handle) {
                    attrs.push((
                        apollo_engine::layout::CANVAS_ATTRIBUTE.to_owned(),
                        handle.to_string(),
                    ));
                }
                if matches!(name.as_str(), "input" | "textarea" | "button" | "select") {
                    attrs.push((
                        apollo_engine::layout::forms::HANDLE_ATTRIBUTE.to_owned(),
                        handle.to_string(),
                    ));
                }
                if let Some(value) = self.values.get(&handle) {
                    attrs.push((
                        apollo_engine::layout::forms::VALUE_ATTRIBUTE.to_owned(),
                        value.clone(),
                    ));
                }
                let mut children = self.export_children(handle, order);
                if let Some(css) = self.sheets.get(&handle) {
                    children = vec![Node::Text(css.clone())];
                }
                Some(Node::Element {
                    name: name.clone(),
                    attrs,
                    children,
                })
            }
            Data::Document => None,
        }
    }

    /// Element handles of `nodes`, the last committed tree, in document order.
    pub fn order(&self) -> &[u32] {
        &self.order
    }

    /// Stores element boxes from a layout of `nodes`, which must be the tree
    /// this document last committed or snapshotted.
    pub fn set_geometry(&mut self, nodes: &[Node], boxes: &[(usize, Rect, bool)]) {
        let mut addresses = Vec::with_capacity(self.order.len());
        fn walk(nodes: &[Node], addresses: &mut Vec<usize>) {
            for node in nodes {
                if let Node::Element { children, .. } = node {
                    addresses.push(std::ptr::from_ref(node) as usize);
                    walk(children, addresses);
                }
            }
        }
        walk(nodes, &mut addresses);
        // The adopted sheets' `<style>`, exported last, has no handle.
        if !self.adopted.is_empty() {
            addresses.pop();
        }
        if addresses.len() != self.order.len() {
            return;
        }
        let index: HashMap<usize, u32> = addresses
            .into_iter()
            .zip(self.order.iter().copied())
            .collect();
        self.geometry = boxes
            .iter()
            .filter_map(|(address, rect, fixed)| Some((*index.get(address)?, (*rect, *fixed))))
            .collect();
        self.geometry_generation = self.generation;
    }

    pub fn geometry_stale(&self) -> bool {
        self.geometry_generation != self.generation
    }

    pub fn set_scroll(&mut self, scroll: i32) {
        self.scroll = scroll;
    }

    /// An element's box on the page. Fixed boxes move with the scroll.
    pub fn rect(&self, handle: u32) -> Option<Rect> {
        self.geometry
            .get(&handle)
            .map(|&(rect, fixed)| self.placed(rect, fixed))
    }

    fn placed(&self, mut rect: Rect, fixed: bool) -> Rect {
        if fixed {
            rect.y += self.scroll;
        }
        rect
    }

    /// The deepest element whose box contains the point: the smallest box,
    /// with fixed overlays above the page.
    pub fn hit(&self, x: i32, y: i32) -> Option<u32> {
        self.geometry
            .iter()
            .map(|(handle, &(rect, fixed))| (*handle, self.placed(rect, fixed), fixed))
            .filter(|(handle, rect, _)| {
                rect.width > 0
                    && rect.height > 0
                    && (rect.x..rect.x + rect.width).contains(&x)
                    && (rect.y..rect.y + rect.height).contains(&y)
                    && self.connected(*handle)
            })
            .min_by_key(|(handle, rect, fixed)| {
                (
                    !fixed,
                    i64::from(rect.width) * i64::from(rect.height),
                    u32::MAX - *handle,
                )
            })
            .map(|(handle, _, _)| handle)
    }

    /// Marks `handle` as a canvas with a surface, so layout draws it.
    pub fn mark_canvas(&mut self, handle: u32) {
        if self.name(handle).as_deref() == Some("canvas") && self.canvases.insert(handle) {
            self.touch(handle);
        }
    }

    fn touch(&mut self, handle: u32) {
        self.generation += 1;
        if self.connected(handle) {
            self.changed = true;
        }
    }

    pub fn connected(&self, mut handle: u32) -> bool {
        for _ in 0..=self.slots.len() {
            if handle == DOCUMENT {
                return true;
            }
            match self.slot(handle).and_then(|slot| slot.parent) {
                Some(parent) => handle = parent,
                None => return false,
            }
        }
        false
    }

    /// 1 for elements, 3 for text, 9 for the document, 0 for no node.
    pub fn kind(&self, handle: u32) -> u32 {
        match self.slot(handle).map(|slot| &slot.data) {
            Some(Data::Element { .. }) => 1,
            Some(Data::Text(_)) => 3,
            Some(Data::Document) => 9,
            None => 0,
        }
    }

    pub fn name(&self, handle: u32) -> Option<String> {
        match &self.slot(handle)?.data {
            Data::Element { name, .. } => Some(name.clone()),
            _ => None,
        }
    }

    pub fn parent(&self, handle: u32) -> Option<u32> {
        self.slot(handle)?.parent
    }

    pub fn children(&self, handle: u32) -> Vec<u32> {
        self.slot(handle)
            .map(|slot| slot.children.clone())
            .unwrap_or_default()
    }

    fn attrs(&self, handle: u32) -> Option<&Vec<(String, String)>> {
        match &self.slot(handle)?.data {
            Data::Element { attrs, .. } => Some(attrs),
            _ => None,
        }
    }

    pub fn attribute(&self, handle: u32, name: &str) -> Option<String> {
        let name = name.to_ascii_lowercase();
        self.attrs(handle)?
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value.clone())
    }

    /// Names and values, flattened.
    pub fn attributes(&self, handle: u32) -> Vec<String> {
        self.attrs(handle)
            .map(|attrs| {
                attrs
                    .iter()
                    .flat_map(|(name, value)| [name.clone(), value.clone()])
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn set_attribute(&mut self, handle: u32, name: &str, value: String) -> bool {
        let name = name.to_ascii_lowercase();
        if !valid_name(&name) || value.len() > MAX_VALUE {
            return false;
        }
        let Some(Slot {
            data: Data::Element { attrs, .. },
            ..
        }) = self.slots.get_mut(handle as usize)
        else {
            return false;
        };
        if let Some((_, old)) = attrs.iter_mut().find(|(key, _)| *key == name) {
            if *old == value {
                return true;
            }
            *old = value;
        } else if attrs.len() < MAX_ATTRIBUTES {
            attrs.push((name, value));
        } else {
            return false;
        }
        self.touch(handle);
        true
    }

    pub fn remove_attribute(&mut self, handle: u32, name: &str) {
        let name = name.to_ascii_lowercase();
        if let Some(Slot {
            data: Data::Element { attrs, .. },
            ..
        }) = self.slots.get_mut(handle as usize)
        {
            let before = attrs.len();
            attrs.retain(|(key, _)| *key != name);
            if attrs.len() != before {
                self.touch(handle);
            }
        }
    }

    pub fn data(&self, handle: u32) -> Option<String> {
        match &self.slot(handle)?.data {
            Data::Text(text) => Some(text.clone()),
            _ => None,
        }
    }

    pub fn set_data(&mut self, handle: u32, value: String) {
        if value.len() > MAX_TEXT {
            return;
        }
        if let Some(Slot {
            data: Data::Text(text),
            ..
        }) = self.slots.get_mut(handle as usize)
        {
            *text = value;
            self.touch(handle);
        }
    }

    pub fn text_content(&self, handle: u32) -> Option<String> {
        match &self.slot(handle)?.data {
            Data::Text(text) => Some(text.clone()),
            Data::Document => None,
            Data::Element { .. } => {
                let mut text = String::new();
                self.collect_text(handle, &mut text);
                Some(text)
            }
        }
    }

    fn collect_text(&self, handle: u32, text: &mut String) {
        for &child in &self.slots[handle as usize].children {
            if text.len() >= MAX_READ {
                return;
            }
            match &self.slots[child as usize].data {
                Data::Text(value) => {
                    let end = value.floor_char_boundary(value.len().min(MAX_READ - text.len()));
                    text.push_str(&value[..end]);
                }
                Data::Element { .. } => self.collect_text(child, text),
                Data::Document => {}
            }
        }
    }

    pub fn set_text_content(&mut self, handle: u32, value: String) {
        match self.kind(handle) {
            3 => self.set_data(handle, value),
            1 if value.len() <= MAX_TEXT => {
                self.clear(handle);
                if !value.is_empty()
                    && let Some(text) = self.allocate(Data::Text(value))
                {
                    self.slots[text as usize].parent = Some(handle);
                    self.slots[handle as usize].children.push(text);
                }
                self.touch(handle);
            }
            _ => {}
        }
    }

    fn clear(&mut self, handle: u32) {
        let children = std::mem::take(&mut self.slots[handle as usize].children);
        for child in children {
            self.slots[child as usize].parent = None;
        }
    }

    pub fn create_element(&mut self, name: &str) -> Option<u32> {
        let name = name.to_ascii_lowercase();
        valid_name(&name).then_some(())?;
        self.allocate(Data::Element {
            name,
            attrs: Vec::new(),
        })
    }

    pub fn create_text(&mut self, value: String) -> Option<u32> {
        (value.len() <= MAX_TEXT).then_some(())?;
        self.allocate(Data::Text(value))
    }

    /// Inserts `child` into `parent` before `before`, or at the end. Moves the
    /// child from its old place; refuses cycles and foreign references.
    pub fn insert(&mut self, parent: u32, child: u32, before: Option<u32>) -> bool {
        if !matches!(self.kind(parent), 1 | 9) || !matches!(self.kind(child), 1 | 3) {
            return false;
        }
        let mut ancestor = Some(parent);
        while let Some(current) = ancestor {
            if current == child {
                return false;
            }
            ancestor = self.slots[current as usize].parent;
        }
        if let Some(before) = before
            && (before == child
                || self.slots.get(before as usize).and_then(|slot| slot.parent) != Some(parent))
        {
            return false;
        }
        self.remove(child);
        let children = &mut self.slots[parent as usize].children;
        let index = before
            .and_then(|before| children.iter().position(|&item| item == before))
            .unwrap_or(children.len());
        children.insert(index, child);
        self.slots[child as usize].parent = Some(parent);
        self.touch(parent);
        true
    }

    pub fn remove(&mut self, child: u32) -> bool {
        let Some(parent) = self.slots.get(child as usize).and_then(|slot| slot.parent) else {
            return false;
        };
        self.touch(parent);
        self.slots[parent as usize]
            .children
            .retain(|&item| item != child);
        self.slots[child as usize].parent = None;
        true
    }

    pub fn clone_node(&mut self, handle: u32, deep: bool) -> Option<u32> {
        let data = match &self.slot(handle)?.data {
            Data::Text(text) => Data::Text(text.clone()),
            Data::Element { name, attrs } => Data::Element {
                name: name.clone(),
                attrs: attrs.clone(),
            },
            Data::Document => return None,
        };
        let copy = self.allocate(data)?;
        if deep {
            for child in self.children(handle) {
                let child = self.clone_node(child, true)?;
                self.slots[child as usize].parent = Some(copy);
                self.slots[copy as usize].children.push(child);
            }
        }
        Some(copy)
    }

    pub fn inner_html(&self, handle: u32) -> String {
        let mut output = String::new();
        let raw = self
            .name(handle)
            .is_some_and(|name| matches!(name.as_str(), "script" | "style"));
        for &child in &self
            .slot(handle)
            .map(|slot| slot.children.clone())
            .unwrap_or_default()
        {
            self.serialize(child, raw, &mut output);
        }
        output
    }

    pub fn outer_html(&self, handle: u32) -> String {
        let mut output = String::new();
        self.serialize(handle, false, &mut output);
        output
    }

    fn serialize(&self, handle: u32, raw: bool, output: &mut String) {
        if output.len() >= MAX_READ {
            return;
        }
        match &self.slots[handle as usize].data {
            Data::Text(text) if raw => output.push_str(text),
            Data::Text(text) => escape(text, false, output),
            Data::Element { name, attrs } => {
                output.push('<');
                output.push_str(name);
                for (key, value) in attrs {
                    output.push(' ');
                    output.push_str(key);
                    output.push_str("=\"");
                    escape(value, true, output);
                    output.push('"');
                }
                output.push('>');
                if VOID.contains(&name.as_str()) {
                    return;
                }
                let raw = matches!(name.as_str(), "script" | "style");
                for &child in &self.slots[handle as usize].children {
                    self.serialize(child, raw, output);
                }
                output.push_str("</");
                output.push_str(name);
                output.push('>');
            }
            Data::Document => {}
        }
    }

    /// Replaces the children of `handle` with parsed markup.
    pub fn set_inner_html(&mut self, handle: u32, html: &str) -> bool {
        if self.kind(handle) != 1 || html.len() > apollo_engine::MAX_INPUT_BYTES {
            return false;
        }
        let Ok(nodes) = apollo_engine::parse(html) else {
            return false;
        };
        self.clear(handle);
        for node in &nodes {
            let Some(child) = self.import(node) else {
                break;
            };
            self.slots[child as usize].parent = Some(handle);
            self.slots[handle as usize].children.push(child);
        }
        self.touch(handle);
        true
    }

    /// Parses markup into detached nodes, for `insertAdjacentHTML` and
    /// `DOMParser`.
    pub fn parse_fragment(&mut self, html: &str) -> Option<Vec<u32>> {
        if html.len() > apollo_engine::MAX_INPUT_BYTES {
            return None;
        }
        let nodes = apollo_engine::parse(html).ok()?;
        nodes.iter().map(|node| self.import(node)).collect()
    }

    pub fn by_id(&self, id: &str) -> Option<u32> {
        let mut stack = vec![DOCUMENT];
        while let Some(handle) = stack.pop() {
            let slot = &self.slots[handle as usize];
            if let Data::Element { attrs, .. } = &slot.data
                && attrs.iter().any(|(key, value)| key == "id" && value == id)
            {
                return Some(handle);
            }
            stack.extend(slot.children.iter().rev());
        }
        None
    }

    /// The element children of `parent`, as selector links.
    fn level<'a>(&'a self, parent: u32) -> Level<'a> {
        let mut level = Level {
            handles: Vec::new(),
            links: Vec::new(),
        };
        for &child in &self.slots[parent as usize].children {
            if let Data::Element { name, attrs } = &self.slots[child as usize].data {
                level.links.push(Link {
                    name,
                    attrs,
                    first_child: level.handles.is_empty(),
                });
                level.handles.push(child);
            }
        }
        level
    }

    /// Levels of `handle`'s ancestors, keyed by parent.
    fn ancestor_levels<'a>(
        &'a self,
        handle: u32,
        levels: &mut HashMap<u32, Level<'a>>,
    ) -> Vec<u32> {
        let mut path = Vec::new();
        let mut current = handle;
        while let Some(parent) = self.slots[current as usize].parent {
            path.push(current);
            current = parent;
        }
        path.reverse();
        for &element in &path {
            if let Some(parent) = self.slots[element as usize].parent {
                levels.entry(parent).or_insert_with(|| self.level(parent));
            }
        }
        path
    }

    fn chain<'m>(
        &self,
        path: &[u32],
        levels: &'m HashMap<u32, Level<'_>>,
    ) -> Option<Vec<(Link<'m>, &'m [Link<'m>])>> {
        path.iter()
            .filter(|&&handle| self.kind(handle) == 1)
            .map(|&handle| {
                let level = levels.get(&self.slots[handle as usize].parent?)?;
                let index = level.handles.iter().position(|&item| item == handle)?;
                Some((level.links[index], &level.links[..index]))
            })
            .collect()
    }

    pub fn matches(&self, handle: u32, selector: &str) -> Option<bool> {
        let query = Query::parse(selector)?;
        if self.kind(handle) != 1 {
            return Some(false);
        }
        let mut levels = HashMap::new();
        let path = self.ancestor_levels(handle, &mut levels);
        Some(
            self.chain(&path, &levels)
                .is_some_and(|chain| query.matches_chain(&chain)),
        )
    }

    /// Descendants of `scope` matching `selector`, in document order; `None`
    /// for a selector outside the supported subset.
    pub fn select(&self, scope: u32, selector: &str, first: bool) -> Option<Vec<u32>> {
        let query = Query::parse(selector)?;
        let mut levels = HashMap::new();
        let path = self.ancestor_levels(scope, &mut levels);
        let mut stack = vec![scope];
        while let Some(parent) = stack.pop() {
            let level = self.level(parent);
            stack.extend(level.handles.iter().rev());
            levels.insert(parent, level);
        }
        let mut chain = self.chain(&path, &levels).unwrap_or_default();
        let mut found = Vec::new();
        self.select_in(scope, &query, &levels, &mut chain, first, &mut found);
        Some(found)
    }

    fn select_in<'m>(
        &self,
        parent: u32,
        query: &Query,
        levels: &'m HashMap<u32, Level<'_>>,
        chain: &mut Vec<(Link<'m>, &'m [Link<'m>])>,
        first: bool,
        found: &mut Vec<u32>,
    ) {
        let Some(level) = levels.get(&parent) else {
            return;
        };
        for (index, &child) in level.handles.iter().enumerate() {
            if first && !found.is_empty() {
                return;
            }
            chain.push((level.links[index], &level.links[..index]));
            if query.matches_chain(chain) {
                found.push(child);
            }
            self.select_in(child, query, levels, chain, first, found);
            chain.pop();
        }
    }
}

struct Level<'a> {
    handles: Vec<u32>,
    links: Vec<Link<'a>>,
}

pub(super) fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | ':' | '.'))
}

fn escape(text: &str, attribute: bool, output: &mut String) {
    for ch in text.chars() {
        match ch {
            '&' => output.push_str("&amp;"),
            '<' if !attribute => output.push_str("&lt;"),
            '>' if !attribute => output.push_str("&gt;"),
            '"' if attribute => output.push_str("&quot;"),
            '\u{a0}' => output.push_str("&nbsp;"),
            _ => output.push(ch),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use apollo_engine::parse;

    #[test]
    fn edits_move_nodes_refuse_cycles_and_commit_back() {
        let nodes = parse("<div id=a><p>um</p></div><div id=b></div>").unwrap();
        let mut document = Document::new(&nodes);
        let a = document.by_id("a").unwrap();
        let b = document.by_id("b").unwrap();
        let p = document.select(DOCUMENT, "#a > p", true).unwrap()[0];
        assert!(!document.insert(p, a, None), "cycle");
        assert!(document.insert(b, p, None));
        assert!(document.children(a).is_empty());
        let span = document.create_element("span").unwrap();
        document.set_attribute(span, "class", "novo".into());
        document.set_text_content(span, "dois".into());
        assert!(document.insert(b, span, Some(p)));
        assert_eq!(
            document.inner_html(b),
            "<span class=\"novo\">dois</span><p>um</p>"
        );
        let mut committed = Vec::new();
        assert!(document.commit(&mut committed));
        assert_eq!(apollo_engine::render_text(&committed), "dois\num");
        assert!(document.set_inner_html(a, "<b>três</b> &amp; quatro"));
        assert_eq!(document.text_content(a).unwrap(), "três & quatro");
        assert!(document.commit(&mut committed));
        assert_eq!(
            document.select(DOCUMENT, "[class=novo]", false).unwrap(),
            [span]
        );
        assert!(document.matches(span, "div#b > span:first-child").unwrap());
        let detached = document.create_element("p").unwrap();
        let generation = document.generation;
        assert!(!document.commit(&mut committed));
        document.set_attribute(detached, "id", "solto".into());
        assert!(!document.changed && document.generation > generation);
        assert_eq!(document.by_id("solto"), None);
    }

    #[test]
    fn geometry_maps_layout_boxes_to_handles_and_hits_the_smallest() {
        let nodes = parse("<div id=fora><span id=dentro>x</span></div>").unwrap();
        let mut document = Document::new(&nodes);
        let snapshot = document.snapshot();
        let Node::Element { children, .. } = &snapshot[0] else {
            panic!()
        };
        let rect = |x, y, width, height| Rect {
            x,
            y,
            width,
            height,
        };
        document.set_geometry(
            &snapshot,
            &[
                (
                    std::ptr::from_ref(&snapshot[0]) as usize,
                    rect(0, 0, 100, 50),
                    false,
                ),
                (
                    std::ptr::from_ref(&children[0]) as usize,
                    rect(10, 10, 20, 20),
                    false,
                ),
            ],
        );
        let outer = document.by_id("fora").unwrap();
        let inner = document.by_id("dentro").unwrap();
        assert_eq!(document.hit(15, 15), Some(inner));
        assert_eq!(document.hit(60, 40), Some(outer));
        assert_eq!(document.hit(200, 40), None);
        assert!(!document.geometry_stale());
        document.set_attribute(inner, "class", "x".into());
        assert!(document.geometry_stale());
    }
}
