//! The UI's two pictures of a workflow, drawn in Rust as SVG (no JavaScript libraries):
//! - a Flowgorithm-style flowchart, top to bottom from Start to End, one shape per node kind;
//! - Blockly-style blocks: a trigger is a hat block, steps chain, IF/Switch/Loop blocks hold one
//!   slot per output, and a node reached a second time (or a loop back) is a "go to" block.
//!
//! Every node's shape carries `data-node="<id>"`; the page only wires clicks to the code panel.
//! Colours come from the page's CSS variables, so both views follow light and dark themes.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write;

/// What the views need to know about a node.
pub struct ViewNode<'a> {
    pub id: &'a str,
    pub name: &'a str,
    /// IR node kind: trigger, condition, integration, flow, transform, action, sub, unsupported.
    pub kind: &'a str,
    /// converted, partial, stub, unsupported.
    pub status: &'a str,
    pub type_label: String,
    pub outputs: Vec<String>,
    pub has_differences: bool,
}

/// `(source, output, target)`.
pub type ViewEdge<'a> = (&'a str, usize, &'a str);

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() > max {
        format!("{}…", s.chars().take(max - 1).collect::<String>())
    } else {
        s.to_string()
    }
}

fn stroke(n: &ViewNode) -> &'static str {
    match n.status {
        "unsupported" => "var(--bad)",
        "partial" | "stub" => "var(--warn)",
        _ if n.has_differences => "var(--warn)",
        "converted" => "var(--ok)",
        _ => "var(--muted)",
    }
}

struct Graph<'a> {
    nodes: Vec<&'a ViewNode<'a>>,
    by_id: HashMap<&'a str, &'a ViewNode<'a>>,
    /// node → [(output, target)] in edge order.
    succ: HashMap<&'a str, Vec<(usize, &'a str)>>,
    preds: HashMap<&'a str, usize>,
}

impl<'a> Graph<'a> {
    fn new(nodes: &'a [ViewNode<'a>], edges: &[ViewEdge<'a>]) -> Self {
        let by_id: HashMap<&str, &ViewNode> = nodes.iter().map(|n| (n.id, n)).collect();
        let mut succ: HashMap<&str, Vec<(usize, &str)>> = nodes.iter().map(|n| (n.id, vec![])).collect();
        let mut preds: HashMap<&str, usize> = nodes.iter().map(|n| (n.id, 0)).collect();
        for &(s, o, d) in edges {
            if by_id.contains_key(s) && by_id.contains_key(d) {
                succ.get_mut(s).unwrap().push((o, d));
                *preds.get_mut(d).unwrap() += 1;
            }
        }
        Graph { nodes: nodes.iter().collect(), by_id, succ, preds }
    }
}

// ----------------------------------------------------------------------------- flowchart

#[derive(Clone, Copy, PartialEq)]
enum Shape {
    Terminal,
    Process,
    Io,
    Decision,
    Loop,
    Sub,
}

fn shape_of(kind: &str) -> Shape {
    match kind {
        "trigger" => Shape::Terminal,
        "condition" => Shape::Decision,
        "integration" => Shape::Io,
        "flow" => Shape::Loop,
        "sub" => Shape::Sub,
        _ => Shape::Process,
    }
}

fn size(s: Shape) -> (f64, f64) {
    match s {
        Shape::Terminal => (150.0, 40.0),
        Shape::Process => (170.0, 46.0),
        Shape::Io => (180.0, 46.0),
        Shape::Decision => (190.0, 74.0),
        Shape::Loop => (180.0, 48.0),
        Shape::Sub => (150.0, 36.0),
    }
}

fn shape_path(s: Shape, x: f64, y: f64, w: f64, h: f64) -> String {
    let (r, k) = (h / 2.0, 14.0);
    match s {
        Shape::Terminal => {
            format!("M{},{y} H{} A{r},{r} 0 0 1 {},{} H{} A{r},{r} 0 0 1 {},{y} Z", x + r, x + w - r, x + w - r, y + h, x + r, x + r)
        }
        Shape::Io => format!("M{},{y} H{} L{},{} H{x} Z", x + k, x + w, x + w - k, y + h),
        Shape::Decision => format!("M{},{y} L{},{} L{},{} L{x},{} Z", x + w / 2.0, x + w, y + h / 2.0, x + w / 2.0, y + h, y + h / 2.0),
        Shape::Loop => {
            format!("M{},{y} H{} L{},{} L{},{} H{} L{x},{} Z", x + k, x + w - k, x + w, y + h / 2.0, x + w - k, y + h, x + k, y + h / 2.0)
        }
        Shape::Process | Shape::Sub => format!("M{x},{y} h{w} v{h} h-{w} Z"),
    }
}

/// Layers by longest path from the starts, ignoring edges that close a loop; each row ordered
/// under its parents with branches by output number (true left of false).
fn layers<'a>(g: &Graph<'a>) -> (Vec<Vec<&'a str>>, HashSet<(&'a str, &'a str)>) {
    let mut state: HashMap<&str, u8> = HashMap::new();
    let mut order: Vec<&str> = vec![];
    let mut back: HashSet<(&str, &str)> = HashSet::new();
    fn visit<'a>(
        id: &'a str,
        g: &Graph<'a>,
        state: &mut HashMap<&'a str, u8>,
        order: &mut Vec<&'a str>,
        back: &mut HashSet<(&'a str, &'a str)>,
    ) {
        state.insert(id, 1);
        for &(_, d) in &g.succ[id] {
            match state.get(d) {
                Some(1) => {
                    back.insert((id, d));
                }
                None => visit(d, g, state, order, back),
                _ => {}
            }
        }
        state.insert(id, 2);
        order.push(id);
    }
    for n in &g.nodes {
        if g.preds[n.id] == 0 && !state.contains_key(n.id) {
            visit(n.id, g, &mut state, &mut order, &mut back);
        }
    }
    for n in &g.nodes {
        if !state.contains_key(n.id) {
            visit(n.id, g, &mut state, &mut order, &mut back);
        }
    }
    order.reverse();
    let mut layer: HashMap<&str, usize> = HashMap::new();
    for &id in &order {
        let l = *layer.entry(id).or_insert(0);
        for &(_, d) in &g.succ[id] {
            if !back.contains(&(id, d)) {
                let e = layer.entry(d).or_insert(0);
                *e = (*e).max(l + 1);
            }
        }
    }
    let mut rows: Vec<Vec<&str>> = vec![];
    for &id in &order {
        let l = layer[id];
        if rows.len() <= l {
            rows.resize(l + 1, vec![]);
        }
        rows[l].push(id);
    }
    let mut rank: HashMap<&str, usize> = HashMap::new();
    for (li, row) in rows.iter_mut().enumerate() {
        if li > 0 {
            let key = |id: &str| -> usize {
                let mut best = usize::MAX;
                for (s, outs) in &g.succ {
                    if let Some(&r) = rank.get(s) {
                        if layer[s] < li {
                            for &(o, d) in outs {
                                if d == id {
                                    best = best.min(r * 100 + o);
                                }
                            }
                        }
                    }
                }
                best
            };
            let keys: HashMap<&str, usize> = row.iter().map(|&id| (id, key(id))).collect();
            row.sort_by_key(|id| keys[id]);
        }
        for (i, &id) in row.iter().enumerate() {
            rank.insert(id, i);
        }
    }
    (rows, back)
}

struct Placed {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    cx: f64,
}

pub fn flowchart_svg(nodes: &[ViewNode], edges: &[ViewEdge]) -> String {
    if nodes.is_empty() {
        return String::new();
    }
    let g = Graph::new(nodes, edges);
    let (rows, back) = layers(&g);
    let (colw, gap, pad) = (230.0, 64.0, 40.0);
    let shape = |id: &str| if id == "__start" || id == "__end" { Shape::Terminal } else { shape_of(g.by_id[id].kind) };
    let mut all: Vec<Vec<&str>> = vec![vec!["__start"]];
    all.extend(rows.iter().cloned());
    all.push(vec!["__end"]);
    let widest = all.iter().map(|r| r.len()).max().unwrap_or(1) as f64;
    let width = (widest * colw + pad * 2.0).max(360.0);
    let mut pos: HashMap<&str, Placed> = HashMap::new();
    let mut y = pad;
    for row in &all {
        let h = row.iter().map(|id| size(shape(id)).1).fold(0.0, f64::max);
        for (i, &id) in row.iter().enumerate() {
            let (w, hh) = size(shape(id));
            let cx = width / 2.0 + (i as f64 - (row.len() as f64 - 1.0) / 2.0) * colw;
            pos.insert(id, Placed { x: cx - w / 2.0, y: y + (h - hh) / 2.0, w, h: hh, cx });
        }
        y += h + gap;
    }
    let height = y - gap + pad;
    let mut s = String::new();
    let _ = write!(
        s,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}" width="{width}" height="{height}" role="img" aria-label="Workflow flowchart"><defs><marker id="arr" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="M0,0 L10,5 L0,10 z" style="fill:var(--muted)"/></marker></defs>"#
    );
    let line = |s: &mut String, d: String, label: &str, lx: f64, ly: f64| {
        let _ = write!(s, r#"<path d="{d}" fill="none" style="stroke:var(--muted)" stroke-width="1.5" marker-end="url(#arr)"/>"#);
        if !label.is_empty() {
            let _ = write!(s, r#"<text class="lbl" x="{lx}" y="{ly}">{}</text>"#, esc(label));
        }
    };
    let down = |a: &Placed, b: &Placed| -> (String, f64, f64) {
        let (x1, y1, x2, y2) = (a.cx, a.y + a.h, b.cx, b.y);
        let my = y1 + gap / 2.0;
        let d = if (x1 - x2).abs() < 0.5 { format!("M{x1},{y1} V{y2}") } else { format!("M{x1},{y1} V{my} H{x2} V{y2}") };
        (d, x2 + 6.0, my + 16.0)
    };
    for &id in rows.first().into_iter().flatten() {
        let (d, ..) = down(&pos["__start"], &pos[id]);
        line(&mut s, d, "", 0.0, 0.0);
    }
    for &(src, o, dst) in edges {
        let (Some(a), Some(b)) = (pos.get(src), pos.get(dst)) else { continue };
        let outs = &g.by_id[src].outputs;
        let label = if outs.len() > 1 { outs.get(o).cloned().unwrap_or_else(|| o.to_string()) } else { String::new() };
        if back.contains(&(src, dst)) {
            let rx = (a.x + a.w).max(b.x + b.w) + 28.0;
            let d = format!("M{},{} H{rx} V{} H{}", a.x + a.w, a.y + a.h / 2.0, b.y + b.h / 2.0, b.x + b.w);
            line(&mut s, d, &label, a.x + a.w + 4.0, a.y + a.h / 2.0 - 6.0);
        } else {
            let (d, lx, ly) = down(a, b);
            line(&mut s, d, &label, lx, ly);
        }
    }
    for n in &g.nodes {
        if g.succ[n.id].is_empty() && n.kind != "sub" {
            let (d, ..) = down(&pos[n.id], &pos["__end"]);
            line(&mut s, d, "", 0.0, 0.0);
        }
    }
    for row in &all {
        for &id in row {
            let p = &pos[id];
            let sh = shape(id);
            let path = shape_path(sh, p.x, p.y, p.w, p.h);
            let max = if sh == Shape::Decision { 18 } else { 22 };
            let ty = p.y + p.h / 2.0 + 4.0;
            match g.by_id.get(id) {
                None => {
                    let label = if id == "__start" { "Start" } else { "End" };
                    let _ = write!(
                        s,
                        r#"<g><path d="{path}" style="fill:var(--info-bg);stroke:var(--info)" stroke-width="2"/><text x="{}" y="{ty}" text-anchor="middle">{label}</text></g>"#,
                        p.cx
                    );
                }
                Some(n) => {
                    let dash = if sh == Shape::Sub || n.status == "unsupported" { r#" stroke-dasharray="5 3""# } else { "" };
                    let _ = write!(
                        s,
                        r#"<g class="node" data-node="{}" tabindex="0" role="button" aria-label="{}: show generated code"><title>{} — {} — {}{}</title><path class="shape" d="{path}" style="fill:var(--panel);stroke:{}" stroke-width="2"{dash}/><text x="{}" y="{ty}" text-anchor="middle">{}</text></g>"#,
                        esc(n.id),
                        esc(n.name),
                        esc(n.name),
                        esc(&n.type_label),
                        n.status,
                        if n.has_differences { " (known differences)" } else { "" },
                        stroke(n),
                        p.cx,
                        esc(&clip(n.name, max))
                    );
                }
            }
        }
    }
    s.push_str("</svg>");
    s
}

// ----------------------------------------------------------------------------- blocks

/// A node, or a reference back to one placed elsewhere.
enum Block<'a> {
    Step { node: &'a ViewNode<'a>, next: Option<Box<Block<'a>>>, arms: Vec<(String, Option<Box<Block<'a>>>)> },
    Goto { name: &'a str, looped: bool, next: Option<Box<Block<'a>>> },
}

struct TreeBuilder<'g, 'a> {
    g: &'g Graph<'a>,
    placed: HashSet<&'a str>,
    on_path: HashSet<&'a str>,
}

impl<'a> TreeBuilder<'_, 'a> {
    /// The targets of one output as a chain: each target in turn, the later ones attached after
    /// the earlier chain's end.
    fn chain(&mut self, targets: &[&'a str]) -> Option<Box<Block<'a>>> {
        let mut blocks: Vec<Block<'a>> = targets.iter().map(|t| self.build(t)).collect();
        let mut head: Option<Box<Block<'a>>> = None;
        while let Some(mut b) = blocks.pop() {
            if let Some(h) = head.take() {
                attach_end(&mut b, h);
            }
            head = Some(Box::new(b));
        }
        head
    }

    fn build(&mut self, id: &'a str) -> Block<'a> {
        let n = self.g.by_id[id];
        if self.on_path.contains(id) {
            return Block::Goto { name: n.name, looped: true, next: None };
        }
        if !self.placed.insert(id) {
            return Block::Goto { name: n.name, looped: false, next: None };
        }
        self.on_path.insert(id);
        let succ = self.g.succ[id].clone();
        let labels = if n.outputs.is_empty() { vec!["main".to_string()] } else { n.outputs.clone() };
        let b = if labels.len() > 1 {
            let arms = labels
                .iter()
                .enumerate()
                .map(|(i, l)| {
                    let ts: Vec<&str> = succ.iter().filter(|(o, _)| *o == i).map(|(_, d)| *d).collect();
                    (l.clone(), self.chain(&ts))
                })
                .collect();
            Block::Step { node: n, next: None, arms }
        } else {
            let ts: Vec<&str> = succ.iter().map(|(_, d)| *d).collect();
            Block::Step { node: n, next: self.chain(&ts), arms: vec![] }
        };
        self.on_path.remove(id);
        b
    }
}

/// Attach `tail` after the last block of `b`'s chain (a branching block or a goto ends a
/// chain, so a tail after one of those is attached to it as its `next`).
fn attach_end<'a>(b: &mut Block<'a>, tail: Box<Block<'a>>) {
    let next = match b {
        Block::Step { next, .. } | Block::Goto { next, .. } => next,
    };
    match next {
        Some(n) => attach_end(n, tail),
        None => *next = Some(tail),
    }
}

/// Blockly's default colours: hue at saturation 0.45, value 0.65.
fn hue(kind: &str, status: &str) -> String {
    let h = if status == "unsupported" {
        0.0
    } else {
        match kind {
            "trigger" => 20.0,
            "condition" => 210.0,
            "integration" => 290.0,
            "flow" => 120.0,
            "sub" => 60.0,
            _ => 160.0,
        }
    };
    hsv(h, 0.45, 0.65)
}

fn hsv(h: f64, s: f64, v: f64) -> String {
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    let to = |f: f64| ((f + m) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", to(r), to(g), to(b))
}

const ROW: f64 = 34.0;
const ARM: f64 = 18.0;
const BAR: f64 = 14.0;
const INDENT: f64 = 56.0;
const CHAR: f64 = 7.2;

fn text_w(s: &str) -> f64 {
    s.chars().count() as f64 * CHAR
}

/// The outline of a statement block with a notch on top (unless it is a hat block) and a tab
/// below, as Blockly's classic renderer draws it.
fn step_outline(x: f64, y: f64, w: f64, h: f64, hat: bool) -> String {
    let top = if hat {
        format!("M{x},{} C{},{} {},{} {},{y} H{}", y + 12.0, x + 20.0, y - 10.0, x + 60.0, y - 10.0, x + 90.0, x + w)
    } else {
        format!("M{x},{y} H{} l6,6 h12 l6,-6 H{}", x + 10.0, x + w)
    };
    format!("{top} V{} H{} l-6,6 h-12 l-6,-6 H{x} Z", y + h, x + 34.0)
}

struct BlockDraw<'s> {
    out: &'s mut String,
    width: f64,
}

impl BlockDraw<'_> {
    /// Draws `b` and its chain at (x, y); returns the chain's height.
    fn chain(&mut self, b: &Block, x: f64, y: f64, hat: bool) -> f64 {
        let (h, next) = match b {
            Block::Goto { name, looped, next } => {
                let label = format!("{} {}", if *looped { "↺ repeat from" } else { "→ continue at" }, name);
                let w = text_w(&label) + 24.0;
                self.width = self.width.max(x + w);
                let _ = write!(
                    self.out,
                    r#"<g class="goto"><path d="{}" fill="{}" stroke="rgba(0,0,0,0.2)"/><text x="{}" y="{}">{}</text></g>"#,
                    step_outline(x, y, w, ROW, false),
                    hsv(330.0, 0.45, 0.65),
                    x + 10.0,
                    y + ROW / 2.0 + 4.0,
                    esc(&label)
                );
                (ROW, next.as_deref())
            }
            Block::Step { node, next, arms } => {
                let name = format!("{}{}", if hat { "when " } else { "" }, node.name);
                let head_w = text_w(&name) + text_w(&node.type_label) + 40.0;
                let colour = hue(node.kind, node.status);
                let _ = write!(
                    self.out,
                    r#"<g class="node" data-node="{}" tabindex="0" role="button" aria-label="{}: show generated code"><title>{} — {}</title>"#,
                    esc(node.id),
                    esc(node.name),
                    esc(node.name),
                    node.status
                );
                let h = if arms.is_empty() {
                    let w = head_w.max(160.0);
                    self.width = self.width.max(x + w);
                    let dash = if node.status == "unsupported" { r#" stroke-dasharray="5 3""# } else { "" };
                    let _ = write!(
                        self.out,
                        r#"<path class="shape" d="{}" fill="{colour}" stroke="rgba(0,0,0,0.27)"{dash}/>"#,
                        step_outline(x, y, w, ROW, hat)
                    );
                    ROW
                } else {
                    // C-shaped block: a header, then per output a label and its slot, then a bar.
                    let w = head_w.max(180.0);
                    let mut d = String::new();
                    let mut cy = y + ROW;
                    let mut inner = vec![];
                    for (label, body) in arms {
                        inner.push((label, cy, body));
                        let bh = body.as_deref().map_or(ARM, measure);
                        cy += bh.max(ARM) + 6.0;
                    }
                    let end = cy + BAR;
                    let _ = write!(
                        d,
                        "{} V{end} H{} l-6,6 h-12 l-6,-6 H{x} Z",
                        if hat {
                            format!("M{x},{} C{},{} {},{} {},{y} H{}", y + 12.0, x + 20.0, y - 10.0, x + 60.0, y - 10.0, x + 90.0, x + w)
                        } else {
                            format!("M{x},{y} H{} l6,6 h12 l6,-6 H{}", x + 10.0, x + w)
                        },
                        x + 34.0
                    );
                    let _ = write!(self.out, r#"<path class="shape" d="{d}" fill="{colour}" stroke="rgba(0,0,0,0.27)"/>"#);
                    // Slots: a lighter cut-out per output, with the output's label on the arm.
                    for (label, sy, body) in &inner {
                        let bh = body.as_deref().map_or(ARM, measure).max(ARM);
                        let _ = write!(
                            self.out,
                            r#"<rect x="{}" y="{sy}" width="{}" height="{bh}" style="fill:var(--bg)" opacity="0.9"/><text class="arm" x="{}" y="{}">{}</text>"#,
                            x + INDENT,
                            w - INDENT,
                            x + 6.0,
                            sy + 13.0,
                            esc(&clip(label, 7))
                        );
                    }
                    self.width = self.width.max(x + w);
                    end - y
                };
                let _ = write!(
                    self.out,
                    r#"<text x="{}" y="{}">{}</text><text class="ty" x="{}" y="{}">{}</text></g>"#,
                    x + 10.0,
                    y + ROW / 2.0 + 4.0,
                    esc(&name),
                    x + 18.0 + text_w(&name),
                    y + ROW / 2.0 + 4.0,
                    esc(&node.type_label)
                );
                // Children are drawn after the parent so they sit on top of its slots.
                let mut sy = y + ROW;
                for (_, body) in arms {
                    if let Some(b) = body {
                        self.chain(b, x + INDENT, sy, false);
                    }
                    sy += body.as_deref().map_or(ARM, measure).max(ARM) + 6.0;
                }
                (h, next.as_deref())
            }
        };
        h + next.map_or(0.0, |n| self.chain(n, x, y + h, false))
    }
}

fn measure(b: &Block) -> f64 {
    match b {
        Block::Goto { next, .. } => ROW + next.as_deref().map_or(0.0, measure),
        Block::Step { next, arms, .. } => {
            let own = if arms.is_empty() {
                ROW
            } else {
                ROW + arms.iter().map(|(_, b)| b.as_deref().map_or(ARM, measure).max(ARM) + 6.0).sum::<f64>() + BAR
            };
            own + next.as_deref().map_or(0.0, measure)
        }
    }
}

pub fn blocks_svg(nodes: &[ViewNode], edges: &[ViewEdge]) -> String {
    if nodes.is_empty() {
        return String::new();
    }
    let g = Graph::new(nodes, edges);
    let mut tb = TreeBuilder { g: &g, placed: HashSet::new(), on_path: HashSet::new() };
    let mut tops: Vec<(bool, Block)> = vec![];
    for n in &g.nodes {
        if g.preds[n.id] == 0 && n.kind != "sub" {
            tops.push((n.kind == "trigger", tb.build(n.id)));
        }
    }
    // Anything not reached from a start (AI sub-nodes, cycles without an entry).
    let rest: BTreeMap<usize, &str> =
        g.nodes.iter().enumerate().filter(|(_, n)| !tb.placed.contains(n.id)).map(|(i, n)| (i, n.id)).collect();
    for id in rest.values() {
        if !tb.placed.contains(id) {
            tops.push((false, tb.build(id)));
        }
    }
    let mut body = String::new();
    let mut draw = BlockDraw { out: &mut body, width: 300.0 };
    let mut y = 24.0;
    for (hat, b) in &tops {
        let h = draw.chain(b, 16.0, y, *hat);
        y += h + 36.0;
    }
    let width = draw.width + 24.0;
    let height = y;
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" class="blocks" viewBox="0 0 {width} {height}" width="{width}" height="{height}" role="img" aria-label="Workflow as blocks">{body}</svg>"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n<'a>(id: &'a str, kind: &'a str, outs: &[&str]) -> ViewNode<'a> {
        ViewNode {
            id,
            name: id,
            kind,
            status: "converted",
            type_label: "x v1".into(),
            outputs: outs.iter().map(|s| s.to_string()).collect(),
            has_differences: false,
        }
    }

    #[test]
    fn branches_loops_and_joins() {
        let nodes = vec![
            n("t", "trigger", &["main"]),
            n("c", "condition", &["true", "false"]),
            n("a", "action", &["main"]),
            n("b", "action", &["main"]),
            n("j", "action", &["main"]),
        ];
        let edges = vec![("t", 0, "c"), ("c", 0, "a"), ("c", 1, "b"), ("a", 0, "j"), ("b", 0, "j"), ("j", 0, "c")];
        let f = flowchart_svg(&nodes, &edges);
        assert!(f.contains(r#"data-node="c""#) && f.contains(">true<") && f.contains(">false<"));
        assert!(f.contains(">Start<") && f.contains(">End<"));
        let b = blocks_svg(&nodes, &edges);
        for id in ["t", "c", "a", "b", "j"] {
            assert_eq!(b.matches(&format!(r#"data-node="{id}""#)).count(), 1, "{id} placed once");
        }
        assert!(b.contains("→ continue at j"), "second path to j is a goto");
        assert!(b.contains("↺ repeat from c"), "loop back is a repeat");
        assert!(b.contains("when t"));
    }

    #[test]
    fn names_are_escaped() {
        let nodes = vec![ViewNode { name: "<b>&\"", ..n("t", "trigger", &[]) }];
        let s = flowchart_svg(&nodes, &[]) + &blocks_svg(&nodes, &[]);
        assert!(!s.contains("<b>&"));
        assert!(s.contains("&lt;b&gt;&amp;&quot;"));
    }
}
