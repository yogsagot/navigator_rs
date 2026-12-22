//! A tree of named nodes, drawn and driven the way DOS Navigator's
//! `TTreeView` is (`TREE.PAS`).
//!
//! **The rows are a flat list**, as DOS Navigator's `DC` collection is: the
//! visible nodes depth first, each knowing its level.  So the tree is a
//! [`ListViewer`] -- its frame, its scroll bar on the frame, its cursor and
//! its wheel -- whose items are those rows, re-flattened whenever a branch
//! opens or closes.  A node is data, as a listing row is, never a widget.
//!
//! **Nodes load lazily.**  A [`TreeNode`] holds a name, whatever the program
//! hangs on it, and either its children or a *loader* that produces them the
//! first time the branch is opened.  DOS Navigator read a drive's whole tree
//! up front, which a filesystem rooted at `/` cannot afford; whether an
//! unopened node has children at all is asked only of a row about to be
//! painted, and remembered.
//!
//! **Every measurement is `TTreeView.Draw`'s**, with DOS Navigator's column 0
//! at the first column inside the frame:
//!
//! * Level 0 -- the root -- starts at column 2, and each level indents three.
//! * An ancestor that still has siblings below draws `│` in its column.
//! * A node's branch is `├───`, or `└───` for a last child.  In the
//!   collapsible view one with children is `├─[+] ` or `├─[-] `; in the
//!   expanded view -- `collapsible` off -- it is `├──┬`.
//! * **The cursor is ` name ` in the cursor colour, begun one column early**,
//!   over the last cell of its branch.  The line under the cursor is not
//!   filled, as a listing's is: only the name is marked.
//! * The view scrolls sideways to keep the cursor's name in sight.
//!
//! The seven colours are `TTreeView`'s: the lines and the ground are the
//! widget's own style (*Normal tree*), and the `node` part takes `:selected`
//! for the cursor -- *Selected node* while the tree has the keyboard,
//! *Selected passive* while it has not, which a sheet says with the owner's
//! `:focused`.
//!
//! **The keys are `TTreeView.HandleCommand`'s, but for two.**  Left and
//! Backspace go to the parent node, and Backspace closes it behind them;
//! Right opens the branch under the cursor and goes to its first child, or
//! down a row when it has none -- where `TTreeView` moved Left and Right up
//! and down, which duplicated the arrows beside them.  Space, `+` and `-` open
//! or close the branch under the cursor; `*` opens every branch already read;
//! typing searches forward for a name starting with what was typed; Enter
//! emits [`ChosenEvent`].  A click on the `[+]` of a row opens it.
//!
//! What opens, closes and moves the cursor is [`TreeCells`], a `Copy` handle
//! of the view's cells, so that an effect -- which cannot hold the tree --
//! can steer a view as well as its own handlers can.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::fmt;
use std::io;
use std::rc::{Rc, Weak};

use navkit::events::{
    CustomEvent, DoubleClickEvent, EventType, KeyEvent, MouseAction, MouseButton, MouseClickEvent,
};
use navkit::glyphs;
use navkit::reactive::{Computed, Reactive};
use navkit::widget::Geometry;
use navkit::{Frame, Handled, Style, Surface, Tree, Widget, WidgetId};

use crate::widgets::dialog::list_viewer::{
    Item, ListKey, ListPainter, ListViewer, ListViewerMarkup,
};

/// Produces a node's children, the first time they are asked for.  An error
/// reads as no children, as Python's `OSError` does.
pub type Loader = Rc<dyn Fn(&TreeNode) -> io::Result<Vec<TreeNode>>>;

/// Answers "has it any children?" without reading them all.
pub type Probe = Rc<dyn Fn(&TreeNode) -> io::Result<bool>>;

struct NodeState {
    name: String,
    data: Option<Rc<dyn Any>>,
    expanded: Cell<bool>,
    parent: RefCell<Weak<NodeState>>,
    loader: Option<Loader>,
    probe: Option<Probe>,
    children: RefCell<Option<Vec<TreeNode>>>,
    has_children: Cell<Option<bool>>,
}

/// One named node, its data, and its children or the means to read them.
///
/// A shared handle: clones are the same node, and two handles are equal only
/// when they are -- Python's `is`.
#[derive(Clone)]
pub struct TreeNode(Rc<NodeState>);

impl PartialEq for TreeNode {
    fn eq(&self, other: &TreeNode) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl fmt::Debug for TreeNode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "TreeNode({:?})", self.names().join("/"))
    }
}

impl TreeNode {
    fn make(
        name: &str,
        loader: Option<Loader>,
        probe: Option<Probe>,
        data: Option<Rc<dyn Any>>,
    ) -> TreeNode {
        TreeNode(Rc::new(NodeState {
            name: name.to_string(),
            data,
            expanded: Cell::new(false),
            parent: RefCell::new(Weak::new()),
            loader,
            probe,
            children: RefCell::new(None),
            has_children: Cell::new(None),
        }))
    }

    /// A node whose children are known now.
    pub fn new(name: &str, children: Vec<TreeNode>) -> TreeNode {
        let node = TreeNode::make(name, None, None, None);
        node.set_children(children);
        node
    }

    /// A node whose children `loader` reads when it is first opened.
    ///
    /// Without a `probe`, an unopened node is assumed to have children until
    /// it is opened and found empty.
    pub fn lazy(name: &str, loader: Loader, probe: Option<Probe>) -> TreeNode {
        TreeNode::make(name, Some(loader), probe, None)
    }

    /// The same node with `data` hung on it: what the program keeps there.
    ///
    /// Made before the node is shared, so it is a constructor's step.
    pub fn with_data(self, data: impl Any) -> TreeNode {
        let state = Rc::try_unwrap(self.0)
            .unwrap_or_else(|_| panic!("data is hung on a node before it is shared"));
        let node = TreeNode(Rc::new(NodeState {
            data: Some(Rc::new(data)),
            ..state
        }));
        for child in node.0.children.borrow().iter().flatten() {
            *child.0.parent.borrow_mut() = Rc::downgrade(&node.0);
        }
        node
    }

    pub fn name(&self) -> &str {
        &self.0.name
    }

    /// The data, if it is a `T`.
    pub fn data<T: Clone + 'static>(&self) -> Option<T> {
        self.0.data.as_ref()?.downcast_ref::<T>().cloned()
    }

    pub fn is_expanded(&self) -> bool {
        self.0.expanded.get()
    }

    pub fn set_expanded(&self, expanded: bool) {
        self.0.expanded.set(expanded);
    }

    pub fn parent(&self) -> Option<TreeNode> {
        self.0.parent.borrow().upgrade().map(TreeNode)
    }

    pub fn is_loaded(&self) -> bool {
        self.0.children.borrow().is_some()
    }

    /// The children, read now if they have not been.
    pub fn children(&self) -> Vec<TreeNode> {
        if !self.is_loaded() {
            let found = match &self.0.loader {
                Some(loader) => loader(self).unwrap_or_default(),
                None => Vec::new(),
            };
            self.set_children(found);
        }
        self.0.children.borrow().clone().unwrap_or_default()
    }

    pub fn set_children(&self, children: Vec<TreeNode>) {
        for child in &children {
            *child.0.parent.borrow_mut() = Rc::downgrade(&self.0);
        }
        self.0.has_children.set(Some(!children.is_empty()));
        *self.0.children.borrow_mut() = Some(children);
    }

    /// Drop the children read so far, to be read again when next asked.
    pub fn forget(&self) {
        if self.0.loader.is_some() {
            *self.0.children.borrow_mut() = None;
            self.0.has_children.set(None);
        }
    }

    /// Whether there is anything to open, asked as cheaply as possible.
    pub fn has_children(&self) -> bool {
        if let Some(known) = self.0.has_children.get() {
            return known;
        }
        let answer = match &self.0.probe {
            Some(probe) => probe(self).unwrap_or(false),
            None => true,
        };
        self.0.has_children.set(Some(answer));
        answer
    }

    /// The names from the root down to this node.
    pub fn names(&self) -> Vec<String> {
        let mut found = Vec::new();
        let mut node = Some(self.clone());
        while let Some(current) = node {
            found.push(current.name().to_string());
            node = current.parent();
        }
        found.reverse();
        found
    }
}

/// A node as the flat list shows it: where it is, and what to draw left of
/// it.
#[derive(Debug, Clone)]
pub struct TreeRow {
    pub node: TreeNode,
    pub level: usize,
    /// Whether a sibling follows this node, which picks `├` over `└`.
    pub more: bool,
    /// For each ancestor level from 1 to `level - 1`, whether that ancestor
    /// has a sibling below it -- where `│` continues past this row.
    pub rails: Vec<bool>,
}

impl fmt::Display for TreeRow {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.node.name())
    }
}

/// Enter on a node, or a double click.  Reaches `on_chosen`.
#[derive(Debug, Clone)]
pub struct ChosenEvent {
    pub node: TreeNode,
}

impl CustomEvent for ChosenEvent {}

fn length(text: &str) -> i32 {
    text.chars().count() as i32
}

/// A view's cells, and everything that opens, closes and moves through it.
#[derive(Debug, Clone, Copy)]
pub struct TreeCells {
    pub root: Reactive<Option<TreeNode>>,
    pub collapsible: Reactive<bool>,
    pub revision: Reactive<u64>,
    pub items: Reactive<Vec<Item>>,
    pub cursor: Reactive<i32>,
}

impl TreeCells {
    /// Build the rows from the root: the view's effect, and [`TreeCells::select`]'s
    /// step when it cannot wait for one.
    pub fn flatten(self) {
        self.revision.get();
        let (root, collapsible) = (self.root.get(), self.collapsible.get());
        let mut rows = Vec::new();
        fn walk(
            node: TreeNode,
            level: usize,
            more: bool,
            rails: Vec<bool>,
            collapsible: bool,
            rows: &mut Vec<Item>,
        ) {
            rows.push(Item::new(TreeRow {
                node: node.clone(),
                level,
                more,
                rails: rails.clone(),
            }));
            if collapsible && !node.is_expanded() {
                return;
            }
            let children = node.children();
            let mut inner = rails;
            if level >= 1 {
                inner.push(more);
            }
            let count = children.len();
            for (index, child) in children.into_iter().enumerate() {
                walk(
                    child,
                    level + 1,
                    index + 1 < count,
                    inner.clone(),
                    collapsible,
                    rows,
                );
            }
        }
        if let Some(root) = root {
            walk(root, 0, false, Vec::new(), collapsible, &mut rows);
        }
        self.items.set(rows);
    }

    /// The row under the cursor.
    pub fn selected_row(self) -> Option<TreeRow> {
        let cursor = self.cursor.get_untracked();
        let items = self.items.get_untracked();
        usize::try_from(cursor)
            .ok()
            .and_then(|at| items.get(at))
            .and_then(|item| item.get::<TreeRow>().cloned())
    }

    pub fn selected_node(self) -> Option<TreeNode> {
        self.selected_row().map(|row| row.node)
    }

    /// The row showing `node`, or -1 while a closed branch hides it.
    pub fn index_of(self, node: &TreeNode) -> i32 {
        self.items
            .get_untracked()
            .iter()
            .position(|item| item.get::<TreeRow>().is_some_and(|row| row.node == *node))
            .map_or(-1, |index| index as i32)
    }

    /// Re-flatten after the node model changed behind the view's back.
    pub fn refresh(self) {
        self.revision.set(self.revision.get_untracked() + 1);
    }

    pub fn expand(self, node: &TreeNode) {
        if !node.is_expanded() {
            node.set_expanded(true);
            self.refresh();
        }
    }

    /// Close `node`; a cursor inside the closed branch moves onto it.
    pub fn collapse(self, node: &TreeNode) {
        if !node.is_expanded() {
            return;
        }
        let mut inside = self.selected_node();
        node.set_expanded(false);
        while let Some(current) = &inside {
            if current == node {
                break;
            }
            inside = current.parent();
        }
        self.refresh();
        if inside.as_ref() == Some(node) {
            self.select(node);
        }
    }

    /// `CollapseBranch`: open a closed branch, close an open one.
    pub fn toggle(self, node: &TreeNode) {
        if !self.collapsible.get_untracked() {
            return;
        }
        if node.is_expanded() {
            self.collapse(node);
        } else if node.has_children() {
            self.expand(node);
            if node.children().is_empty() {
                self.refresh();
            }
        }
    }

    /// `*`: open every branch that has been read already.
    ///
    /// Not every branch there is -- a tree rooted at `/` would read the whole
    /// disk -- but every branch whose children are in hand.
    pub fn expand_all(self) {
        fn open_loaded(node: &TreeNode) {
            if node.is_loaded() && !node.children().is_empty() {
                node.set_expanded(true);
                for child in node.children() {
                    open_loaded(&child);
                }
            }
        }
        if let Some(root) = self.root.get_untracked() {
            open_loaded(&root);
            self.refresh();
        }
    }

    /// Put the cursor on `node`, opening every branch above it.
    pub fn select(self, node: &TreeNode) {
        let mut parent = node.parent();
        let mut changed = false;
        while let Some(current) = parent {
            if !current.is_expanded() {
                current.set_expanded(true);
                changed = true;
            }
            parent = current.parent();
        }
        if changed {
            self.refresh();
            navkit::reactive::untracked(|| self.flatten());
        }
        let index = self.index_of(node);
        if index >= 0 {
            self.cursor.set(index);
        }
    }

    /// Find the node at the path `names` from the root and put the cursor on
    /// it.
    ///
    /// As far as the path goes: a name that is not there stops the walk, and
    /// the cursor lands on the deepest node that was found.
    pub fn locate<S: AsRef<str>>(self, names: &[S]) -> Option<TreeNode> {
        let mut node = self.root.get_untracked()?;
        let mut names = names;
        if names
            .first()
            .is_some_and(|first| first.as_ref() == node.name())
        {
            names = &names[1..];
        }
        for name in names {
            match node
                .children()
                .into_iter()
                .find(|child| child.name() == name.as_ref())
            {
                Some(child) => node = child,
                None => break,
            }
        }
        self.select(&node);
        Some(node)
    }
}

/// The rows of a [`TreeNode`] tree, with branches drawn between them.
pub struct TreeView {
    pub list: ListViewer,
    /// The tree.  Assigning another one shows it from the top.
    pub root: Reactive<Option<TreeNode>>,
    /// Whether branches open and close (`[+]` and `[-]`), or the whole tree
    /// is always shown (`┬`) -- `TTreeView`'s `Parital`.
    pub collapsible: Reactive<bool>,
    /// Bumped whenever a branch opens, closes or is re-read: the node model
    /// is not reactive, and this one counter stands for all of it.
    pub revision: Reactive<u64>,
    /// What has been typed of a name being searched for, or "" while not.
    pub search: Reactive<String>,
    pub selected_node: Computed<Option<TreeNode>>,
    /// How far the rows are scrolled sideways: `Delta.X`.
    ///
    /// Far enough that the cursor's name ends inside the view, and never so
    /// far that its own branch leaves it.
    pub shift: Computed<i32>,
}

impl std::ops::Deref for TreeView {
    type Target = ListViewer;

    fn deref(&self) -> &ListViewer {
        &self.list
    }
}

impl TreeView {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, TreeView::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> TreeView {
        let list = ListViewer::build(tree, id, geometry);
        let selected = list.selected;
        let selected_node = Computed::new(move || {
            selected
                .get()
                .and_then(|item| item.get::<TreeRow>().map(|row| row.node.clone()))
        })
        .named("TreeView.selected_node");
        let inner_width = list.inner_width;
        let shift = Computed::new(move || {
            let Some(row) = selected
                .get()
                .and_then(|item| item.get::<TreeRow>().cloned())
            else {
                return 0;
            };
            let inner = inner_width.get().max(1);
            let level = row.level as i32;
            let need = level * 3 + 6 + length(row.node.name());
            (need - inner).max(0).min(level * 3 - 4).max(0)
        })
        .named("TreeView.shift");
        TreeView {
            list,
            root: Reactive::new(None).named("TreeView.root"),
            collapsible: Reactive::new(true).named("TreeView.collapsible"),
            revision: Reactive::new(0).named("TreeView.revision"),
            search: Reactive::new(String::new()).named("TreeView.search"),
            selected_node,
            shift,
        }
    }

    pub fn cells(&self) -> TreeCells {
        TreeCells {
            root: self.root,
            collapsible: self.collapsible,
            revision: self.revision,
            items: self.list.items,
            cursor: self.list.cursor,
        }
    }

    // -- geometry ---------------------------------------------------------

    /// `├ └ ─ │ ┬` -- always single, whatever frame the widget has.
    fn chars(&self) -> [char; 5] {
        let tier = self.list.control().geometry.glyphs();
        let [_, _, bottom_left, _, horizontal, vertical] = glyphs::charset("single", tier);
        let joins = glyphs::joins("single", tier);
        [joins[0], bottom_left, horizontal, vertical, joins[2]]
    }

    /// The branch drawn left of a row's name, as `TTreeView.Draw` builds it.
    pub fn branch(&self, row: &TreeRow) -> String {
        if row.level == 0 {
            return String::new();
        }
        let [tee, corner, horizontal, _, down] = self.chars();
        let start = if row.more { tee } else { corner };
        let node = &row.node;
        if node.has_children() && (!node.is_loaded() || !node.children().is_empty()) {
            if self.collapsible.get() {
                let mark = if node.is_expanded() { '-' } else { '+' };
                return format!("{start}{horizontal}[{mark}] ");
            }
            return format!("{start}{horizontal}{horizontal}{down}");
        }
        format!("{start}{}", horizontal.to_string().repeat(3))
    }

    /// Where a row's name starts, in DOS Navigator's columns.
    pub fn name_column(&self, row: &TreeRow) -> i32 {
        2 + 3 * (row.level as i32 - 1).max(0) + length(&self.branch(row))
    }

    // -- input ------------------------------------------------------------

    /// Move to the next row, from `start` on and round, whose name begins
    /// with `text`.
    /// Open `node` and put the cursor on its first child, or on the next
    /// row when it has none.
    pub fn descend(&self, node: &TreeNode) {
        let cells = self.cells();
        let children = if node.has_children() {
            node.children()
        } else {
            Vec::new()
        };
        match children.first() {
            Some(first) => cells.select(first),
            None => {
                // A node assumed to have children may have been read and
                // found empty, and its `[+]` has to go.
                cells.refresh();
                self.list.move_cursor(1);
            }
        }
    }

    fn search_for(&self, text: &str, start: i32) {
        let wanted = text.to_lowercase();
        let rows: Vec<String> = self
            .list
            .items
            .get_untracked()
            .iter()
            .map(|item| item.to_string().to_lowercase())
            .collect();
        let count = rows.len() as i32;
        for step in 0..count {
            let index = (start + step).rem_euclid(count);
            if rows[index as usize].starts_with(&wanted) {
                self.search.set(text.to_string());
                self.list.cursor.set(index);
                return;
            }
        }
    }

    /// Enter or a double click: tell whoever holds the tree.
    async fn choose(&mut self, id: WidgetId, tree: &mut Tree) -> bool {
        let Some(node) = self.selected_node.get_untracked() else {
            return false;
        };
        self.emit(id, tree, ChosenEvent { node }).await;
        true
    }
}

impl ListPainter for TreeView {
    /// Never: a tree marks the cursor's name, not the line it is on.
    fn row_selected(&self, _list: &ListViewer, _index: usize) -> bool {
        false
    }

    fn render_row(
        &self,
        list: &ListViewer,
        frame: &Frame,
        surface: &mut dyn Surface,
        y: i32,
        index: usize,
        item: &Item,
    ) {
        let Some(row) = item.get::<TreeRow>() else {
            return;
        };
        let line_style = frame.style;
        let [_, _, _, vertical, _] = self.chars();
        let (shift, inset) = (self.shift.get(), list.inset.get());
        let inner = list.inner_width.get();
        let mut put = |column: i32, text: &str, style: Style| {
            let mut x = column - shift;
            if x + length(text) <= 0 || x >= inner {
                return;
            }
            let mut text: String = text.to_string();
            if x < 0 {
                text = text.chars().skip((-x) as usize).collect();
                x = 0;
            }
            surface.draw_text(inset + x, y, &text, style, Some(inner - x));
        };
        let mut column = 2;
        for &more in &row.rails {
            if more {
                put(column, &vertical.to_string(), line_style);
            }
            column += 3;
        }
        let branch = self.branch(row);
        put(column, &branch, line_style);
        let name_at = column + length(&branch);
        let geometry = &list.control().geometry;
        if index as i32 == list.cursor.get() {
            let selected = geometry.part_style("node", &[], &[("selected", true)]);
            put(name_at - 1, &format!(" {} ", row.node.name()), selected);
        } else {
            put(
                name_at,
                row.node.name(),
                geometry.part_style("node", &[], &[]),
            );
        }
    }
}

impl Widget for TreeView {
    /// The node names; `:selected` for the cursor.
    fn parts(&self) -> &'static [&'static str] {
        &["node"]
    }

    fn emits(&self) -> Vec<EventType> {
        vec![EventType::of::<ChosenEvent>()]
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.list)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.list)
    }

    fn type_names(&self) -> Vec<&'static str> {
        let mut names = vec!["TreeView"];
        names.extend(ListViewerMarkup::TYPE_NAMES);
        names
    }

    /// `ListViewer`'s: the size alone.
    fn layout(&mut self, id: WidgetId, tree: &mut Tree, width: i32, height: i32) {
        self.list.layout(id, tree, width, height);
    }

    /// The rows first, then `ListViewer`'s two: the rows have to exist
    /// before a cursor can be clamped onto them.
    fn mounted(&mut self, id: WidgetId, tree: &mut Tree) {
        let cells = self.cells();
        tree.effect(id, move || cells.flatten())
            .named("TreeView.flatten");
        self.list.declare_effects(id, tree);
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.list.paint(frame, surface, self);
    }

    /// The caret sits after what has been typed, while a search is on.
    fn cursor_position(&self) -> Option<(i32, i32)> {
        let search = self.search.get();
        if search.is_empty() {
            return None;
        }
        let row = self.list.selected.get()?.get::<TreeRow>()?.clone();
        let inset = self.list.inset.get();
        let row_y =
            inset + self.list.header.get() + self.list.cursor.get() - self.list.scroll.get();
        Some((
            inset + self.name_column(&row) - self.shift.get() + length(&search),
            row_y,
        ))
    }

    fn on_key<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a KeyEvent,
    ) -> Handled<'a> {
        Box::pin(async move {
            if self.list.control().geometry.inert.get() {
                return false;
            }
            let cells = self.cells();
            let searching = !self.search.get_untracked().is_empty();
            let char = event.char.filter(|_| event.is_printable());
            if let Some(char) = char
                && "+- ".contains(char)
                && !searching
            {
                if let Some(node) = cells.selected_node() {
                    cells.toggle(&node);
                }
                return true;
            }
            if event.char == Some('*') && !searching {
                cells.expand_all();
                return true;
            }
            if let Some(char) = char
                && char != ' '
            {
                let text = format!("{}{char}", self.search.get_untracked());
                self.search_for(&text, self.list.cursor.get_untracked());
                return true;
            }
            if event.matches(&["backspace"]) && searching {
                let mut text = self.search.get_untracked();
                text.pop();
                self.search.set(text);
                return true;
            }
            if searching {
                self.search.set(String::new());
                if event.matches(&["escape"]) {
                    return true;
                }
            }
            let node = cells.selected_node();
            if event.matches(&["left", "backspace"]) {
                if let Some(parent) = node.as_ref().and_then(|node| node.parent()) {
                    if event.matches(&["backspace"]) {
                        // Closing the branch brings the cursor out onto it.
                        cells.collapse(&parent);
                    } else {
                        cells.select(&parent);
                    }
                }
                return true;
            }
            if event.matches(&["right"]) {
                if let Some(node) = node {
                    self.descend(&node);
                }
                return true;
            }
            match self.list.take_key(event) {
                ListKey::Declined => false,
                ListKey::Taken => true,
                ListKey::Choose => self.choose(id, tree).await,
            }
        })
    }

    /// A press on a row's `[+]` opens it; anywhere else, as a list.
    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        if event.action == MouseAction::Press
            && event.button == MouseButton::Left
            && !self.list.control().geometry.inert.get()
            && self.collapsible.get()
            && let Some(index) = self.list.row_at(event.y)
            && let Some(row) = self
                .list
                .items
                .with(|items| items[index].get::<TreeRow>().cloned())
        {
            let column = event.x - self.list.inset.get() + self.shift.get();
            let start = 2 + 3 * (row.level as i32 - 1).max(0) + 1;
            if row.level > 0 && start <= column && column < start + 3 {
                tree.focus(id);
                self.list.cursor.set(index as i32);
                self.cells().toggle(&row.node);
                return navkit::handled(true);
            }
        }
        navkit::handled(self.list.take_press(id, tree, event))
    }

    fn on_double_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a DoubleClickEvent,
    ) -> Handled<'a> {
        Box::pin(async move {
            match self.list.take_double_click(event) {
                ListKey::Choose => self.choose(id, tree).await,
                _ => false,
            }
        })
    }

    fn on_custom_event<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        self.list.on_custom_event(id, tree, event)
    }
}
