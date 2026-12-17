//! デモ用ホスト。四角と丸を動かす小さなノード辞書と、検証・実行系。
//!
//! パーサーは構文だけを見る。ここがピンの存在、向き、型の整合、既定ピンの解決、
//! 実行辺の分岐の可否、実行順序といった「意味」をすべて決める。

use crate::{Diagnostic, EdgeKind, Endpoint, Program, Severity, Span, Value};
use std::collections::{BTreeMap, HashMap, HashSet};

// ---------------------------------------------------------------- 値とノード辞書

#[derive(Debug, Clone, PartialEq)]
pub enum Val {
    Num(f64),
    Bool(bool),
    Str(String),
    /// 図形ノードへの参照（ノード名）。
    Ref(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VT {
    Num,
    Bool,
    Str,
    Ref,
    Any,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinKind {
    ExecIn,
    ExecOut,
    DataIn,
    DataOut,
}

#[derive(Debug, Clone)]
pub enum Def {
    Num(f64),
    Bool(bool),
    Str(&'static str),
}

impl Def {
    fn val(&self) -> Val {
        match self {
            Def::Num(n) => Val::Num(*n),
            Def::Bool(b) => Val::Bool(*b),
            Def::Str(s) => Val::Str((*s).to_string()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct PinDef {
    pub name: &'static str,
    pub kind: PinKind,
    pub vt: VT,
    pub default: Option<Def>,
}

#[derive(Debug, Clone)]
pub struct TypeDef {
    pub name: &'static str,
    pub pins: Vec<PinDef>,
    /// ピン名を省略した実行辺の始点になるピン。
    pub exec_out: Option<&'static str>,
    /// ピン名を省略したデータ辺の始点になるピン。
    pub data_out: Option<&'static str>,
}

impl TypeDef {
    pub fn pin(&self, name: &str) -> Option<&PinDef> {
        self.pins.iter().find(|p| p.name == name)
    }
}

fn ei() -> PinDef {
    PinDef { name: "exec", kind: PinKind::ExecIn, vt: VT::Any, default: None }
}
fn eo(name: &'static str) -> PinDef {
    PinDef { name, kind: PinKind::ExecOut, vt: VT::Any, default: None }
}
fn di(name: &'static str, vt: VT, default: Option<Def>) -> PinDef {
    PinDef { name, kind: PinKind::DataIn, vt, default }
}
fn dout(name: &'static str, vt: VT) -> PinDef {
    PinDef { name, kind: PinKind::DataOut, vt, default: None }
}

fn event(name: &'static str) -> TypeDef {
    TypeDef { name, pins: vec![eo("then")], exec_out: Some("then"), data_out: None }
}
fn key_event(name: &'static str) -> TypeDef {
    TypeDef {
        name,
        pins: vec![eo("then"), di("key", VT::Str, None)],
        exec_out: Some("then"),
        data_out: None,
    }
}
fn shape(name: &'static str) -> TypeDef {
    TypeDef {
        name,
        pins: vec![
            di("x", VT::Num, Some(Def::Num(0.0))),
            di("y", VT::Num, Some(Def::Num(0.0))),
            di("size", VT::Num, Some(Def::Num(40.0))),
            di("angle", VT::Num, Some(Def::Num(0.0))),
            di("color", VT::Str, Some(Def::Str("steelblue"))),
            di("label", VT::Bool, Some(Def::Bool(true))),
            dout("ref", VT::Ref),
        ],
        exec_out: None,
        data_out: Some("ref"),
    }
}
fn rect(name: &'static str) -> TypeDef {
    TypeDef {
        name,
        pins: vec![
            di("x", VT::Num, Some(Def::Num(0.0))),
            di("y", VT::Num, Some(Def::Num(0.0))),
            di("w", VT::Num, Some(Def::Num(60.0))),
            di("h", VT::Num, Some(Def::Num(20.0))),
            di("angle", VT::Num, Some(Def::Num(0.0))),
            di("color", VT::Str, Some(Def::Str("steelblue"))),
            di("label", VT::Bool, Some(Def::Bool(true))),
            // count > 1 で格子状に複製する。i 番目は x + (i % cols) * step_x、y + (i / cols) * step_y
            di("count", VT::Num, Some(Def::Num(1.0))),
            di("cols", VT::Num, Some(Def::Num(0.0))),
            di("step_x", VT::Num, Some(Def::Num(0.0))),
            di("step_y", VT::Num, Some(Def::Num(0.0))),
            dout("ref", VT::Ref),
        ],
        exec_out: None,
        data_out: Some("ref"),
    }
}
fn action(name: &'static str, extra: Vec<PinDef>) -> TypeDef {
    let mut pins = vec![ei(), eo("then")];
    pins.extend(extra);
    TypeDef { name, pins, exec_out: Some("then"), data_out: None }
}
fn pure(name: &'static str, pins: Vec<PinDef>) -> TypeDef {
    TypeDef { name, pins, exec_out: None, data_out: Some("value") }
}

/// ノード型の辞書。ここに無い型は検証エラーになる。
pub fn lookup(name: &str) -> Option<TypeDef> {
    let n0 = || Some(Def::Num(0.0));
    Some(match name {
        "Tick" => event("Tick"),
        "BeginPlay" => event("BeginPlay"),
        "KeyDown" => key_event("KeyDown"),
        "KeyUp" => key_event("KeyUp"),
        "KeyHeld" => key_event("KeyHeld"),
        "Square" => shape("Square"),
        "Circle" => shape("Circle"),
        "Rect" => rect("Rect"),
        "Hide" => action("Hide", vec![di("target", VT::Ref, None)]),
        "Overlaps" => pure(
            "Overlaps",
            vec![di("a", VT::Ref, None), di("b", VT::Ref, None), dout("value", VT::Bool)],
        ),
        "AddPosition" => action(
            "AddPosition",
            vec![di("target", VT::Ref, None), di("dx", VT::Num, n0()), di("dy", VT::Num, n0())],
        ),
        "SetPosition" => action(
            "SetPosition",
            vec![di("target", VT::Ref, None), di("x", VT::Num, n0()), di("y", VT::Num, n0())],
        ),
        "AddRotation" => action(
            "AddRotation",
            vec![di("target", VT::Ref, None), di("deg", VT::Num, n0())],
        ),
        "SetColor" => action(
            "SetColor",
            vec![di("target", VT::Ref, None), di("color", VT::Str, None)],
        ),
        "SetVariable" => action(
            "SetVariable",
            vec![di("name", VT::Str, None), di("value", VT::Any, None)],
        ),
        "Branch" => TypeDef {
            name: "Branch",
            pins: vec![ei(), di("condition", VT::Bool, None), eo("true"), eo("false")],
            exec_out: None,
            data_out: None,
        },
        "ForEach" => TypeDef {
            name: "ForEach",
            pins: vec![
                ei(),
                PinDef { name: "break", kind: PinKind::ExecIn, vt: VT::Any, default: None },
                di("group", VT::Ref, None),
                eo("body"),
                eo("done"),
                dout("item", VT::Ref),
            ],
            exec_out: None,
            data_out: Some("item"),
        },
        "Sequence" => TypeDef {
            name: "Sequence",
            pins: vec![ei(), eo("then_0"), eo("then_1"), eo("then_2"), eo("then_3")],
            exec_out: None,
            data_out: None,
        },
        "Time" => pure("Time", vec![dout("value", VT::Num)]),
        "Sin" => pure(
            "Sin",
            vec![
                di("x", VT::Num, n0()),
                di("amp", VT::Num, Some(Def::Num(1.0))),
                di("freq", VT::Num, Some(Def::Num(1.0))),
                dout("value", VT::Num),
            ],
        ),
        "Add" => pure("Add", vec![di("a", VT::Num, n0()), di("b", VT::Num, n0()), dout("value", VT::Num)]),
        "Mul" => pure(
            "Mul",
            vec![
                di("a", VT::Num, Some(Def::Num(1.0))),
                di("b", VT::Num, Some(Def::Num(1.0))),
                dout("value", VT::Num),
            ],
        ),
        "Clamp" => pure(
            "Clamp",
            vec![
                di("x", VT::Num, n0()),
                di("min", VT::Num, Some(Def::Num(0.0))),
                di("max", VT::Num, Some(Def::Num(1.0))),
                dout("value", VT::Num),
            ],
        ),
        // 出力が x と y の2つあるので、既定の出力ピンは置かず、`pos.x` のように必ず指定させる
        "GetPosition" => TypeDef {
            name: "GetPosition",
            pins: vec![di("target", VT::Ref, None), dout("x", VT::Num), dout("y", VT::Num)],
            exec_out: None,
            data_out: None,
        },
        "Greater" => pure("Greater", vec![di("a", VT::Num, n0()), di("b", VT::Num, n0()), dout("value", VT::Bool)]),
        "Less" => pure("Less", vec![di("a", VT::Num, n0()), di("b", VT::Num, n0()), dout("value", VT::Bool)]),
        "GetVariable" => pure("GetVariable", vec![di("name", VT::Str, None), dout("value", VT::Any)]),
        _ => return None,
    })
}

// ---------------------------------------------------------------- 検証

/// 検証を通ったグラフ。ピン名はすべて省略なしの形に正規化済み。
#[derive(Debug, Default)]
pub struct Graph {
    pub types: HashMap<String, TypeDef>,
    /// (ノード, 出力実行ピン) -> 次に実行するノード
    /// (ノード, 出力ピン) → つなぎ先の (ノード, 入力ピン)
    pub exec_next: HashMap<(String, String), Vec<(String, String)>>,
    /// (ノード, 入力データピン) -> (ノード, 出力データピン)
    pub data_src: HashMap<(String, String), (String, String)>,
    /// (ノード, 入力データピン) -> 引数で与えた初期値
    pub args: HashMap<(String, String), Val>,
}

/// 入力ピンに値を入れるもの
#[derive(Clone, Copy)]
enum Input {
    /// 宣言の引数
    Arg,
    /// リテラル辺（`5 ==> s`）
    Literal,
    /// データ辺
    Data,
}

impl Input {
    fn label(self) -> &'static str {
        match self {
            Input::Arg => "引数",
            Input::Literal => "リテラル辺",
            Input::Data => "データ辺",
        }
    }
}

fn hd(code: &'static str, message: String, span: Span) -> Diagnostic {
    Diagnostic { code, severity: Severity::Error, message, span }
}

fn is_shape_type(t: &str) -> bool {
    matches!(t, "Square" | "Circle" | "Rect")
}

fn literal(v: &Value) -> Val {
    match v {
        Value::Int { value, .. } => Val::Num(*value as f64),
        Value::Float { value, .. } => Val::Num(*value),
        Value::Bool(b) => Val::Bool(*b),
        Value::String(s) | Value::Ident(s) => Val::Str(s.clone()),
    }
}

fn accepts(vt: VT, v: &Val) -> bool {
    matches!(
        (vt, v),
        (VT::Any, _) | (VT::Num, Val::Num(_)) | (VT::Bool, Val::Bool(_)) | (VT::Str, Val::Str(_))
    )
}

/// 型ごとの既定の入力（データ）ピン。複数の入力があって決められない型は持たない
fn default_data_in(ty: &str) -> Option<&'static str> {
    match ty {
        "Sin" | "Clamp" => Some("x"),
        "AddRotation" => Some("deg"),
        "SetColor" => Some("color"),
        "SetVariable" => Some("value"),
        "Hide" => Some("target"),
        "Branch" => Some("condition"),
        _ => None,
    }
}

fn pin_name(ep: &Endpoint, default: Option<&'static str>) -> Result<String, String> {
    match ep.pin.len() {
        0 => default
            .map(|s| s.to_string())
            .ok_or_else(|| format!("'{}' にはピン名が必要", ep.node)),
        1 => Ok(ep.pin[0].clone()),
        _ => Err(format!("'{}' のピンのメンバ指定はこのホストでは使えない", ep.node)),
    }
}

fn find_pin<'a>(
    td: &'a TypeDef,
    node: &str,
    pin: &str,
    want: PinKind,
    what: &str,
) -> Result<&'a PinDef, String> {
    match td.pin(pin) {
        Some(p) if p.kind == want => Ok(p),
        Some(_) => Err(format!("'{}.{}' は{}ではない（型 {}）", node, pin, what, td.name)),
        None => Err(format!("型 {} に '{}' というピンはない（{}）", td.name, pin, node)),
    }
}

/// 構文を通ったプログラムを、このホストの辞書に照らして検証する。
pub fn check(p: &Program) -> Result<Graph, Vec<Diagnostic>> {
    if p.has_errors() {
        return Err(vec![hd("HE000", "構文エラーがあるので検証しない".into(), Span::default())]);
    }
    let mut diags: Vec<Diagnostic> = Vec::new();
    let mut g = Graph::default();
    let spans: HashMap<&str, Span> = p.nodes.iter().map(|n| (n.name.as_str(), n.span)).collect();

    // 図形の入力ピンに「ノード名」を引数として書ける。参照先は型が出そろってから確かめる
    let mut refs: Vec<(Span, String, String)> = Vec::new();
    // 既定ピンを解決したあとの (ノード, 入力ピン) ごとに、値を入れたもの（引数、リテラル辺、データ辺）
    let mut inputs: HashMap<(String, String), Vec<(Span, Input)>> = HashMap::new();

    // 1. 型の解決。宣言のないノードは、名前を型として辞書から引く
    for n in &p.nodes {
        let tname = n.ty.as_deref().unwrap_or(&n.name);
        let Some(td) = lookup(tname) else {
            let msg = if n.declared {
                format!("未知のノード型 '{}'", tname)
            } else {
                format!("'{}' は宣言がなく、同名のノード型もない", tname)
            };
            diags.push(hd("HE001", msg, n.span));
            continue;
        };
        for a in &n.args {
            let pin = match a.path.len() {
                0 => default_data_in(td.name).and_then(|n| td.pin(n)),
                1 => td.pin(&a.path[0]),
                _ => None,
            };
            if let Some(pd) = pin.filter(|pd| pd.kind == PinKind::DataIn) {
                let what = if a.literal { Input::Literal } else { Input::Arg };
                inputs.entry((n.name.clone(), pd.name.to_string())).or_default().push((a.span, what));
            }
            match pin {
                Some(pd) if pd.kind == PinKind::DataIn && pd.vt == VT::Ref => match &a.value {
                    Value::Ident(name) => {
                        g.args.insert((n.name.clone(), pd.name.to_string()), Val::Ref(name.clone()));
                        refs.push((a.span, a.path.join("."), name.clone()));
                    }
                    _ => diags.push(hd(
                        "HE003",
                        format!("引数 '{}' には図形のノード名を書く", a.path.join(".")),
                        a.span,
                    )),
                },
                Some(pd) if pd.kind == PinKind::DataIn => {
                    let v = literal(&a.value);
                    if accepts(pd.vt, &v) {
                        g.args.insert((n.name.clone(), pd.name.to_string()), v);
                    } else {
                        diags.push(hd(
                            "HE003",
                            format!("引数 '{}' の値の型が合わない（型 {}）", a.path.join("."), td.name),
                            a.span,
                        ));
                    }
                }
                _ if a.path.is_empty() => diags.push(hd(
                    "HE002",
                    format!("型 {} に既定の入力ピンはない（ピン名を書く）", td.name),
                    a.span,
                )),
                _ => diags.push(hd(
                    "HE002",
                    format!("型 {} に入力ピン '{}' はない", td.name, a.path.join(".")),
                    a.span,
                )),
            }
        }
        g.types.insert(n.name.clone(), td);
    }

    for (span, pin, name) in refs {
        match g.types.get(&name) {
            Some(t) if is_shape_type(t.name) => {}
            Some(t) => diags.push(hd(
                "HE003",
                format!("引数 '{}' が参照する '{}' は図形ではない（型 {}）", pin, name, t.name),
                span,
            )),
            None => diags.push(hd("HE003", format!("引数 '{}' が参照する '{}' というノードがない", pin, name), span)),
        }
    }

    // 2. 辺の検証と正規化
    for e in &p.edges {
        let (Some(ft), Some(tt)) = (g.types.get(&e.from.node).cloned(), g.types.get(&e.to.node).cloned())
        else {
            continue; // 型が未解決の辺は、型のエラーだけを報告する
        };
        let h2 = |r: Result<String, String>| r.map_err(|m| ("HE002", m));
        let r: Result<(), (&'static str, String)> = (|| match e.kind {
            EdgeKind::Exec => {
                let fp = h2(pin_name(&e.from, ft.exec_out))?;
                h2(find_pin(&ft, &e.from.node, &fp, PinKind::ExecOut, "出力の実行ピン").map(|_| String::new()))?;
                let tp = h2(pin_name(&e.to, Some("exec")))?;
                h2(find_pin(&tt, &e.to.node, &tp, PinKind::ExecIn, "入力の実行ピン").map(|_| String::new()))?;
                g.exec_next
                    .entry((e.from.node.clone(), fp))
                    .or_default()
                    .push((e.to.node.clone(), tp));
                Ok(())
            }
            EdgeKind::Data => {
                let fp = h2(pin_name(&e.from, ft.data_out))?;
                let fpd = find_pin(&ft, &e.from.node, &fp, PinKind::DataOut, "出力のデータピン")
                    .map_err(|m| ("HE002", m))?;
                let tp = h2(pin_name(&e.to, default_data_in(tt.name)))?;
                let tpd = find_pin(&tt, &e.to.node, &tp, PinKind::DataIn, "入力のデータピン")
                    .map_err(|m| ("HE002", m))?;
                if fpd.vt != tpd.vt && fpd.vt != VT::Any && tpd.vt != VT::Any {
                    return Err((
                        "HE003",
                        format!(
                            "'{}.{}' ({:?}) を '{}.{}' ({:?}) につなげない",
                            e.from.node, fp, fpd.vt, e.to.node, tp, tpd.vt
                        ),
                    ));
                }
                inputs.entry((e.to.node.clone(), tp.clone())).or_default().push((e.span, Input::Data));
                g.data_src
                    .insert((e.to.node.clone(), tp), (e.from.node.clone(), fp));
                Ok(())
            }
        })();
        if let Err((code, msg)) = r {
            diags.push(hd(code, msg, e.span));
        }
    }

    // 2b. 既定ピンを解決したあとで、同じ入力ピンに値が重なればエラー。
    // 完全に同じパスの重なりはパーサーが E003/E004 にしているので、ここに来るのは既定ピン経由のもの。
    // 宣言の引数とデータ辺の組み合わせだけは、データ辺が勝つので許す
    for ((node, pin), mut list) in inputs {
        list.sort_by_key(|(s, _)| (s.line, s.col));
        for (k, (span, what)) in list.iter().enumerate() {
            let clash = list[..k].iter().find(|(_, w)| {
                !matches!((w, what), (Input::Arg, Input::Data) | (Input::Data, Input::Arg))
            });
            if let Some((first, fw)) = clash {
                diags.push(hd(
                    "HE006",
                    format!("入力 '{}.{}' にはすでに {} 行目の{}がある", node, pin, first.line, fw.label()),
                    *span,
                ));
            }
        }
    }

    // 3. 実行辺の分岐は Sequence を使う
    for ((node, pin), targets) in &g.exec_next {
        if targets.len() > 1 {
            diags.push(hd(
                "HE005",
                format!("'{}.{}' から実行辺が {} 本出ている（分岐には Sequence を使う）", node, pin, targets.len()),
                spans.get(node.as_str()).copied().unwrap_or_default(),
            ));
        }
    }

    // 4. 必須の入力
    for (name, td) in &g.types {
        for pd in td.pins.iter().filter(|p| p.kind == PinKind::DataIn && p.default.is_none()) {
            let key = (name.clone(), pd.name.to_string());
            if !g.data_src.contains_key(&key) && !g.args.contains_key(&key) {
                diags.push(hd(
                    "HE004",
                    format!("'{}' の必須の入力 '{}' に接続も引数もない", name, pd.name),
                    spans.get(name.as_str()).copied().unwrap_or_default(),
                ));
            }
        }
    }

    if diags.is_empty() {
        Ok(g)
    } else {
        diags.sort_by_key(|d| (d.span.line, d.span.col, d.code));
        diags.dedup_by(|a, b| a.code == b.code && a.message == b.message && a.span == b.span);
        Err(diags)
    }
}

// ---------------------------------------------------------------- 実行

#[derive(Debug, Clone, PartialEq)]
pub struct ShapeState {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub angle: f64,
    pub color: String,
    pub visible: bool,
    pub label: bool,
}

#[derive(Debug, Clone)]
pub struct Trace {
    /// (ノード名, "square"、"circle"、"rect" のどれか)
    pub shapes: Vec<(String, String)>,
    pub frames: Vec<Vec<ShapeState>>,
    pub dt: f64,
}

struct Rt<'a> {
    g: &'a Graph,
    shapes: Vec<ShapeState>,
    idx: HashMap<String, usize>,
    /// 図形ノード名 → 実体のキー（単体は名前そのまま、count > 1 は "名前#番号"）
    members: HashMap<String, Vec<String>>,
    /// ForEach ノード名 → 今の繰り返し位置
    cur: HashMap<String, usize>,
    /// break を受け取った ForEach ノード
    breaking: std::collections::HashSet<String>,
    vars: HashMap<String, Val>,
    t: f64,
    steps: usize,
}

fn as_num(v: Val) -> Result<f64, String> {
    match v {
        Val::Num(n) => Ok(n),
        other => Err(format!("数値が必要: {:?}", other)),
    }
}
fn as_bool(v: Val) -> Result<bool, String> {
    match v {
        Val::Bool(b) => Ok(b),
        other => Err(format!("真偽値が必要: {:?}", other)),
    }
}
fn as_str(v: Val) -> Result<String, String> {
    match v {
        Val::Str(s) => Ok(s),
        other => Err(format!("文字列が必要: {:?}", other)),
    }
}

impl<'a> Rt<'a> {
    fn eval_in(&self, node: &str, pin: &str, depth: usize) -> Result<Val, String> {
        if depth > 64 {
            return Err("データ辺が深すぎる（循環？）".into());
        }
        let g = self.g;
        let key = (node.to_string(), pin.to_string());
        if let Some((fnode, fpin)) = g.data_src.get(&key) {
            return self.eval_out(fnode, fpin, depth + 1); // データ辺が引数に勝つ
        }
        if let Some(v) = g.args.get(&key) {
            return Ok(v.clone());
        }
        g.types[node]
            .pin(pin)
            .and_then(|p| p.default.as_ref())
            .map(Def::val)
            .ok_or_else(|| format!("{}.{} に値がない", node, pin))
    }

    fn num(&self, node: &str, pin: &str, depth: usize) -> Result<f64, String> {
        self.eval_in(node, pin, depth).and_then(as_num)
    }

    fn eval_out(&self, node: &str, pin: &str, depth: usize) -> Result<Val, String> {
        match self.g.types[node].name {
            "Square" | "Circle" | "Rect" => Ok(Val::Ref(node.to_string())),
            "ForEach" => {
                let group = match self.eval_in(node, "group", depth)? {
                    Val::Ref(n) => n,
                    other => return Err(format!("{}.group が図形ではない: {:?}", node, other)),
                };
                let i = *self.cur.get(node).ok_or_else(|| format!("{}.item は繰り返しの外では使えない", node))?;
                Ok(Val::Ref(self.members[&group][i].clone()))
            }
            "Overlaps" => {
                let (a, b) = (self.shape_idx(node, "a")?, self.shape_idx(node, "b")?);
                let (sa, sb) = (&self.shapes[a], &self.shapes[b]);
                // 軸に平行な矩形どうしの重なり判定（円は外接する正方形、回転は無視）。隠れた図形は重ならない
                Ok(Val::Bool(
                    sa.visible
                        && sb.visible
                        && (sa.x - sb.x).abs() < (sa.w + sb.w) / 2.0
                        && (sa.y - sb.y).abs() < (sa.h + sb.h) / 2.0,
                ))
            }
            "Time" => Ok(Val::Num(self.t)),
            "Sin" => {
                let x = self.num(node, "x", depth)?;
                let amp = self.num(node, "amp", depth)?;
                let freq = self.num(node, "freq", depth)?;
                Ok(Val::Num(amp * (x * freq).sin()))
            }
            "Clamp" => {
                let (x, lo, hi) = (self.num(node, "x", depth)?, self.num(node, "min", depth)?, self.num(node, "max", depth)?);
                Ok(Val::Num(x.max(lo).min(hi)))
            }
            "GetPosition" => {
                let i = self.target(node)?;
                Ok(Val::Num(if pin == "x" { self.shapes[i].x } else { self.shapes[i].y }))
            }
            "Add" => Ok(Val::Num(self.num(node, "a", depth)? + self.num(node, "b", depth)?)),
            "Mul" => Ok(Val::Num(self.num(node, "a", depth)? * self.num(node, "b", depth)?)),
            "Greater" => Ok(Val::Bool(self.num(node, "a", depth)? > self.num(node, "b", depth)?)),
            "Less" => Ok(Val::Bool(self.num(node, "a", depth)? < self.num(node, "b", depth)?)),
            "GetVariable" => {
                let name = as_str(self.eval_in(node, "name", depth)?)?;
                Ok(self.vars.get(&name).cloned().unwrap_or(Val::Num(0.0)))
            }
            other => Err(format!("型 {} は値を出力しない", other)),
        }
    }

    fn shape_idx(&self, node: &str, pin: &str) -> Result<usize, String> {
        match self.eval_in(node, pin, 0)? {
            Val::Ref(n) => self
                .idx
                .get(&n)
                .copied()
                .ok_or_else(|| format!("{}.{}: '{}' は単体の図形ではない（ForEach で回す）", node, pin, n)),
            other => Err(format!("{}.{} が図形ではない: {:?}", node, pin, other)),
        }
    }

    fn target(&self, node: &str) -> Result<usize, String> {
        self.shape_idx(node, "target")
    }

    fn fire(&mut self, node: &str, pin: &str, depth: usize) -> Result<(), String> {
        let g = self.g;
        if let Some(next) = g.exec_next.get(&(node.to_string(), pin.to_string())) {
            for (t, tpin) in next {
                self.run_node(t, tpin, depth + 1)?;
            }
        }
        Ok(())
    }

    fn run_node(&mut self, node: &str, in_pin: &str, depth: usize) -> Result<(), String> {
        if depth > 256 {
            return Err("実行が深すぎる（循環？）".into());
        }
        self.steps += 1;
        if self.steps > 100_000 {
            return Err("1フレームの実行ステップが多すぎる".into());
        }
        let g = self.g;
        if in_pin == "break" {
            // ForEach.break: 今の body が終わったらループを抜ける
            if !self.cur.contains_key(node) {
                return Err(format!("{}.break は繰り返しの外では使えない", node));
            }
            self.breaking.insert(node.to_string());
            return Ok(());
        }
        match g.types[node].name {
            "AddPosition" => {
                let i = self.target(node)?;
                let (dx, dy) = (self.num(node, "dx", 0)?, self.num(node, "dy", 0)?);
                self.shapes[i].x += dx;
                self.shapes[i].y += dy;
                self.fire(node, "then", depth)
            }
            "SetPosition" => {
                let i = self.target(node)?;
                let (x, y) = (self.num(node, "x", 0)?, self.num(node, "y", 0)?);
                self.shapes[i].x = x;
                self.shapes[i].y = y;
                self.fire(node, "then", depth)
            }
            "Hide" => {
                let i = self.target(node)?;
                self.shapes[i].visible = false;
                self.fire(node, "then", depth)
            }
            "AddRotation" => {
                let i = self.target(node)?;
                let deg = self.num(node, "deg", 0)?;
                self.shapes[i].angle += deg;
                self.fire(node, "then", depth)
            }
            "SetColor" => {
                let i = self.target(node)?;
                let c = as_str(self.eval_in(node, "color", 0)?)?;
                self.shapes[i].color = c;
                self.fire(node, "then", depth)
            }
            "SetVariable" => {
                let name = as_str(self.eval_in(node, "name", 0)?)?;
                let v = self.eval_in(node, "value", 0)?;
                self.vars.insert(name, v);
                self.fire(node, "then", depth)
            }
            "Branch" => {
                let c = as_bool(self.eval_in(node, "condition", 0)?)?;
                self.fire(node, if c { "true" } else { "false" }, depth)
            }
            "ForEach" => {
                let group = match self.eval_in(node, "group", 0)? {
                    Val::Ref(n) => n,
                    other => return Err(format!("{}.group が図形ではない: {:?}", node, other)),
                };
                let n = self.members[&group].len();
                for i in 0..n {
                    self.cur.insert(node.to_string(), i);
                    self.fire(node, "body", depth)?;
                    if self.breaking.remove(node) {
                        break;
                    }
                }
                self.cur.remove(node);
                self.fire(node, "done", depth)
            }
            "Sequence" => {
                for pin in ["then_0", "then_1", "then_2", "then_3"] {
                    self.fire(node, pin, depth)?;
                }
                Ok(())
            }
            other => Err(format!("型 {} は実行できない", other)),
        }
    }
}

/// キー入力なしで実行する。
pub fn run(g: &Graph, frames: usize) -> Result<Trace, String> {
    run_with_input(g, frames, &[])
}

/// `frames` フレームぶん実行して、各フレームの図形の状態を返す。
///
/// 1フレームは 1/30 秒。`held[f]` は f フレーム目に押されているキーの一覧（足りない分は空）。
/// 1フレーム内の起動順は BeginPlay（最初のフレームだけ）、KeyDown、KeyUp、KeyHeld、Tick。
/// 同じ種類のイベントノードは名前の昇順に起動する（記述順には依存しない）。
/// キー名は `ArrowLeft`、`Space`、`a` のような文字列（ブラウザの `event.key` に近い）。
pub fn run_with_input(g: &Graph, frames: usize, held: &[Vec<String>]) -> Result<Trace, String> {
    let dt = 1.0 / 30.0;
    let mut rt = Rt {
        g,
        shapes: Vec::new(),
        idx: HashMap::new(),
        members: HashMap::new(),
        cur: HashMap::new(),
        breaking: std::collections::HashSet::new(),
        vars: HashMap::new(),
        t: 0.0,
        steps: 0,
    };

    let sorted_of = |type_names: &[&str]| -> Vec<String> {
        let mut v: Vec<String> = g
            .types
            .iter()
            .filter(|(_, t)| type_names.contains(&t.name))
            .map(|(n, _)| n.clone())
            .collect();
        v.sort();
        v
    };

    let mut kinds = Vec::new();
    for name in sorted_of(&["Square", "Circle", "Rect"]) {
        let ty = g.types[&name].name;
        let (w, h) = if ty == "Rect" {
            (rt.num(&name, "w", 0)?, rt.num(&name, "h", 0)?)
        } else {
            let size = rt.num(&name, "size", 0)?;
            (size, size)
        };
        let (x0, y0) = (rt.num(&name, "x", 0)?, rt.num(&name, "y", 0)?);
        let (count, cols, sx, sy) = if ty == "Rect" {
            let count = rt.num(&name, "count", 0)?.round().max(1.0).min(1000.0) as usize;
            let cols = rt.num(&name, "cols", 0)?.round().max(0.0) as usize;
            (count, if cols == 0 { count } else { cols }, rt.num(&name, "step_x", 0)?, rt.num(&name, "step_y", 0)?)
        } else {
            (1, 1, 0.0, 0.0)
        };
        let kind = match ty {
            "Square" => "square",
            "Circle" => "circle",
            _ => "rect",
        };
        let mut keys = Vec::new();
        for i in 0..count {
            let key = if count == 1 { name.clone() } else { format!("{}#{}", name, i) };
            let s = ShapeState {
                x: x0 + (i % cols) as f64 * sx,
                y: y0 + (i / cols) as f64 * sy,
                w,
                h,
                angle: rt.num(&name, "angle", 0)?,
                color: as_str(rt.eval_in(&name, "color", 0)?)?,
                visible: true,
                label: as_bool(rt.eval_in(&name, "label", 0)?)?,
            };
            rt.idx.insert(key.clone(), rt.shapes.len());
            rt.shapes.push(s);
            kinds.push((key.clone(), kind.to_string()));
            keys.push(key);
        }
        rt.members.insert(name, keys);
    }

    let begin = sorted_of(&["BeginPlay"]);
    let tick = sorted_of(&["Tick"]);
    let mut key_nodes: HashMap<&str, Vec<(String, String)>> = HashMap::new();
    for tn in ["KeyDown", "KeyUp", "KeyHeld"] {
        let mut v = Vec::new();
        for n in sorted_of(&[tn]) {
            let k = as_str(rt.eval_in(&n, "key", 0)?)?;
            v.push((n, k));
        }
        key_nodes.insert(tn, v);
    }

    let mut prev: HashSet<String> = HashSet::new();
    let mut out = Vec::with_capacity(frames);
    for f in 0..frames {
        rt.t = f as f64 * dt;
        rt.steps = 0;
        let ctx = |e: String| format!("フレーム {}: {}", f, e);
        let cur: HashSet<String> = held.get(f).map(|v| v.iter().cloned().collect()).unwrap_or_default();
        if f == 0 {
            for b in &begin {
                rt.fire(b, "then", 0).map_err(ctx)?;
            }
        }
        for (n, k) in &key_nodes["KeyDown"] {
            if cur.contains(k) && !prev.contains(k) {
                rt.fire(n, "then", 0).map_err(ctx)?;
            }
        }
        for (n, k) in &key_nodes["KeyUp"] {
            if !cur.contains(k) && prev.contains(k) {
                rt.fire(n, "then", 0).map_err(ctx)?;
            }
        }
        for (n, k) in &key_nodes["KeyHeld"] {
            if cur.contains(k) {
                rt.fire(n, "then", 0).map_err(ctx)?;
            }
        }
        for t in &tick {
            rt.fire(t, "then", 0).map_err(ctx)?;
        }
        prev = cur;
        out.push(rt.shapes.clone());
    }
    Ok(Trace { shapes: kinds, frames: out, dt })
}


// ---------------------------------------------------------------- ビューアへの受け渡し

fn val_json(v: &Val) -> String {
    match v {
        Val::Num(n) if n.is_finite() => format!("{}", n),
        Val::Num(_) => "0".into(),
        Val::Bool(b) => format!("{}", b),
        Val::Str(s) => crate::j_str(s),
        Val::Ref(s) => format!("{{\"ref\": {}}}", crate::j_str(s)),
    }
}

fn nested<T>(m: &HashMap<(String, String), T>, f: impl Fn(&T) -> String) -> String {
    let mut by_node: BTreeMap<&str, BTreeMap<&str, String>> = BTreeMap::new();
    for ((n, p), v) in m {
        by_node.entry(n).or_default().insert(p, f(v));
    }
    let nodes: Vec<String> = by_node
        .iter()
        .map(|(n, pins)| {
            let ps: Vec<String> = pins
                .iter()
                .map(|(p, v)| format!("{}: {}", crate::j_str(p), v))
                .collect();
            format!("{}: {{{}}}", crate::j_str(n), ps.join(", "))
        })
        .collect();
    format!("{{{}}}", nodes.join(", "))
}

/// 検証を通ったグラフを JSON にする。ブラウザ側の実行系（viewer.rs の JS）が読む。
/// ピン名はすべて省略なしの形に正規化済みで、辞書の既定値も同梱する。
pub fn graph_json(g: &Graph) -> String {
    let types: BTreeMap<&str, &str> = g.types.iter().map(|(n, t)| (n.as_str(), t.name)).collect();
    let types_json = types
        .iter()
        .map(|(n, t)| format!("{}: {}", crate::j_str(n), crate::j_str(t)))
        .collect::<Vec<_>>()
        .join(", ");

    let mut used: BTreeMap<&str, &TypeDef> = BTreeMap::new();
    for t in g.types.values() {
        used.insert(t.name, t);
    }
    let defaults = used
        .iter()
        .map(|(tn, td)| {
            let pins = td
                .pins
                .iter()
                .filter(|p| p.kind == PinKind::DataIn)
                .filter_map(|p| p.default.as_ref().map(|d| format!("{}: {}", crate::j_str(p.name), val_json(&d.val()))))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{}: {{{}}}", crate::j_str(tn), pins)
        })
        .collect::<Vec<_>>()
        .join(", ");

    let exec_next = nested(&g.exec_next, |v| {
        format!(
            "[{}]",
            v.iter()
                .map(|(n, p)| format!("[{}, {}]", crate::j_str(n), crate::j_str(p)))
                .collect::<Vec<_>>()
                .join(", ")
        )
    });
    let data_src = nested(&g.data_src, |(n, p)| format!("[{}, {}]", crate::j_str(n), crate::j_str(p)));
    let args = nested(&g.args, val_json);

    format!(
        "{{\"types\": {{{}}},\n \"defaults\": {{{}}},\n \"args\": {},\n \"execNext\": {},\n \"dataSrc\": {}}}",
        types_json, defaults, args, exec_next, data_src
    )
}

// ---------------------------------------------------------------- テスト

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse;

    pub const SPIN: &str = "# 四角が回る\nsq[Square x=-100 y=0 size=60 color=tomato]\nspin[AddRotation deg=4]\nTick --> spin\nsq ==> spin.target\n";

    pub const ORBIT: &str = "\
# 円が sin 波で動き、2秒を過ぎたら金色になる
ball[Circle x=-150 y=0 size=36 color=dodgerblue]
t[Time]
px[Mul b=60]
px2[Add b=-150]
wave[Sin amp=80 freq=3]
move[SetPosition]
late[Greater b=2]
check[Branch]
recolor[SetColor color=gold]

Tick --> seq
seq[Sequence]
seq.then_0 --> move
seq.then_1 --> check

t ==> px.a
px ==> px2.a
px2 ==> move.x
t ==> wave.x
wave ==> move.y
ball ==> move.target
t ==> late.a
late ==> check.condition
check.true --> recolor
ball ==> recolor.target
";

    fn checked(src: &str) -> Result<Graph, Vec<Diagnostic>> {
        check(&parse(src))
    }

    fn codes(src: &str) -> Vec<&'static str> {
        match checked(src) {
            Ok(_) => vec![],
            Err(d) => d.iter().map(|d| d.code).collect(),
        }
    }

    /// `s` の既定の入力ピンは `deg`。必須の target はつないでおく
    const ROT: &str = "sq[Square]\nTick --> s\nsq ==> s.target\n";

    fn check_lines(extra: &str) -> Vec<Diagnostic> {
        checked(&format!("{ROT}{extra}")).err().unwrap_or_default()
    }

    #[test]
    fn values_colliding_through_the_default_pin_are_errors() {
        // 行 4 以降が衝突する。診断は後の行にだけ付き、先の行を示す
        for (extra, first) in [
            ("s[AddRotation deg=1]\n5 ==> s\n", "4 行目の引数"),
            ("5 ==> s\ns[AddRotation deg=1]\n", "4 行目のリテラル辺"),
            ("s[AddRotation]\n5 ==> s\nt[Time]\nt ==> s.deg\n", "5 行目のリテラル辺"),
            ("s[AddRotation]\nt[Time]\nt ==> s.deg\n5 ==> s\n", "6 行目のデータ辺"),
            ("s[AddRotation]\nt[Time]\nt ==> s\nu[Time]\nu ==> s.deg\n", "6 行目のデータ辺"),
        ] {
            let d = check_lines(extra);
            assert_eq!(d.iter().map(|d| d.code).collect::<Vec<_>>(), vec!["HE006"], "{extra:?}");
            let last = format!("{ROT}{extra}").lines().count();
            assert_eq!(d[0].span.line, last, "{extra:?}");
            assert!(d[0].message.contains(first), "{extra:?}: {}", d[0].message);
        }
    }

    #[test]
    fn declared_argument_loses_to_data_edge_through_the_default_pin() {
        let g = checked(&format!("{ROT}s[AddRotation deg=1]\nt[Time]\nt ==> s\n")).unwrap();
        assert_eq!(g.data_src[&("s".to_string(), "deg".to_string())].0, "t");
    }

    #[test]
    fn spin_rotates_four_degrees_per_frame() {
        let g = checked(SPIN).unwrap();
        let tr = run(&g, 10).unwrap();
        assert_eq!(tr.shapes, vec![("sq".to_string(), "square".to_string())]);
        assert_eq!(tr.frames[0][0].angle, 4.0);
        assert_eq!(tr.frames[9][0].angle, 40.0);
        assert_eq!(tr.frames[9][0].x, -100.0);
    }

    #[test]
    fn orbit_follows_time_and_recolors_after_two_seconds() {
        let g = checked(ORBIT).unwrap();
        let tr = run(&g, 120).unwrap();
        let f = 30; // t = 1.0
        let s = &tr.frames[f][0];
        assert!((s.x - (-150.0 + 60.0)).abs() < 1e-9);
        assert!((s.y - 80.0 * (3.0f64).sin()).abs() < 1e-9);
        assert_eq!(s.color, "dodgerblue");
        assert_eq!(tr.frames[60][0].color, "dodgerblue"); // t = 2.0 ちょうどは Greater ではない
        assert_eq!(tr.frames[61][0].color, "gold");
    }

    #[test]
    fn line_order_does_not_change_the_result() {
        let base = run(&checked(ORBIT).unwrap(), 90).unwrap().frames;
        let mut lines: Vec<&str> = ORBIT.lines().collect();
        lines.reverse();
        let rev = run(&checked(&lines.join("\n")).unwrap(), 90).unwrap().frames;
        assert_eq!(base, rev);
    }

    #[test]
    fn begin_play_runs_once() {
        let src = "sq[Square]\nmv[AddPosition dx=10]\nBeginPlay --> mv\nsq ==> mv.target\nTick --> nothing\nnothing[SetVariable name=\"a\" value=1]\n";
        let tr = run(&checked(src).unwrap(), 5).unwrap();
        assert_eq!(tr.frames[0][0].x, 10.0);
        assert_eq!(tr.frames[4][0].x, 10.0);
    }

    #[test]
    fn variables_and_merge_of_exec_edges() {
        // 2つのイベントが同じノードに合流する（どちらでも実行される）
        let src = "sq[Square]\nmv[AddPosition dx=1]\nBeginPlay --> mv\nTick --> mv\nsq ==> mv.target\n";
        let tr = run(&checked(src).unwrap(), 3).unwrap();
        assert_eq!(tr.frames[0][0].x, 2.0); // 0 フレーム目は BeginPlay と Tick の両方
        assert_eq!(tr.frames[2][0].x, 4.0);
    }

    #[test]
    fn h001_unknown_type_and_unresolvable_implicit_node() {
        assert_eq!(codes("a[Nope]\n"), vec!["HE001"]);
        assert_eq!(codes("Tock --> a\na[AddRotation]\n").first(), Some(&"HE001"));
    }

    #[test]
    fn h002_unknown_pin_or_wrong_direction() {
        assert!(codes("Tick --> s\ns[AddRotation deg=1 nope=2]\n").contains(&"HE002"));
        assert!(codes("sq[Square]\nTick --> sq\n").contains(&"HE002")); // Square に exec はない
        assert!(codes("sq[Square]\ns[AddRotation]\nTick --> s\nsq ==> s.dx\ns ==> sq.x\n").contains(&"HE002"));
        assert!(codes("t[Time]\ns[AddPosition]\nTick --> s\nt ==> s\n").contains(&"HE002")); // 入力ピン名の省略
    }

    #[test]
    fn h003_type_mismatch() {
        assert!(codes("t[Time]\ns[AddRotation]\nTick --> s\nt ==> s.target\n").contains(&"HE003"));
        assert_eq!(codes("sq[Square x=\"a\"]\n"), vec!["HE003"]);
    }

    #[test]
    fn h004_missing_required_input() {
        assert_eq!(codes("Tick --> s\ns[AddRotation deg=1]\n"), vec!["HE004"]);
    }

    #[test]
    fn h005_exec_fan_out_needs_sequence() {
        let src = "sq[Square]\na[AddRotation]\nb[AddRotation]\nTick --> a\nTick --> b\nsq ==> a.target\nsq ==> b.target\n";
        assert_eq!(codes(src), vec!["HE005"]);
    }

    #[test]
    fn data_edge_beats_argument() {
        let src = "sq[Square]\nt[Time]\nmv[SetPosition x=999]\nTick --> mv\nsq ==> mv.target\nt ==> mv.x\n";
        let tr = run(&checked(src).unwrap(), 31).unwrap();
        assert!((tr.frames[30][0].x - 1.0).abs() < 1e-9);
    }

    #[test]
    fn syntax_errors_stop_before_the_host() {
        assert_eq!(codes("a --> b c\n"), vec!["HE000"]);
    }
    const KEYS: &str = "\
p[Square x=0 y=0 size=50]
l[KeyHeld key=ArrowLeft]
r[KeyHeld key=ArrowRight]
jump[KeyDown key=Space]
land[KeyUp key=Space]
goL[AddPosition dx=-4]
goR[AddPosition dx=4]
up[SetPosition y=30]
down[SetPosition y=0]
l --> goL
r --> goR
jump --> up
land --> down
p ==> goL.target
p ==> goR.target
p ==> up.target
p ==> down.target
";

    fn held(frames: &[&[&str]]) -> Vec<Vec<String>> {
        frames.iter().map(|f| f.iter().map(|k| k.to_string()).collect()).collect()
    }

    #[test]
    fn key_held_acts_every_frame_while_pressed() {
        let g = checked(KEYS).unwrap();
        let h = held(&[&[], &["ArrowRight"], &["ArrowRight"], &["ArrowRight", "ArrowLeft"], &[]]);
        let tr = run_with_input(&g, 5, &h).unwrap();
        let xs: Vec<f64> = tr.frames.iter().map(|f| f[0].x).collect();
        assert_eq!(xs, vec![0.0, 4.0, 8.0, 8.0, 8.0]); // 左右同時は打ち消し合う
    }

    #[test]
    fn key_down_and_up_fire_once_per_edge() {
        let g = checked(KEYS).unwrap();
        let h = held(&[&[], &["Space"], &["Space"], &["Space"], &[], &[]]);
        let tr = run_with_input(&g, 6, &h).unwrap();
        let ys: Vec<f64> = tr.frames.iter().map(|f| f[0].y).collect();
        assert_eq!(ys, vec![0.0, 30.0, 30.0, 30.0, 0.0, 0.0]);
    }

    #[test]
    fn key_down_does_not_refire_while_held_and_order_is_down_up_held_tick() {
        // 同じフレームに KeyDown と KeyHeld があれば、KeyDown が先
        let src = "p[Square]\nd[KeyDown key=a]\nh[KeyHeld key=a]\nsetx[SetPosition x=100]\nadd[AddPosition dx=1]\nd --> setx\nh --> add\np ==> setx.target\np ==> add.target\n";
        let g = checked(src).unwrap();
        let tr = run_with_input(&g, 3, &held(&[&["a"], &["a"], &["a"]])).unwrap();
        let xs: Vec<f64> = tr.frames.iter().map(|f| f[0].x).collect();
        assert_eq!(xs, vec![101.0, 102.0, 103.0]);
    }

    #[test]
    fn key_event_needs_a_key() {
        assert_eq!(codes("k[KeyDown]\n"), vec!["HE004"]);
    }

    #[test]
    fn graph_json_is_normalized() {
        let g = checked(SPIN).unwrap();
        let j = graph_json(&g);
        assert!(j.contains("\"spin\": \"AddRotation\""));
        assert!(j.contains("\"execNext\": {\"Tick\": {\"then\": [[\"spin\", \"exec\"]]}}"));
        assert!(j.contains("\"dataSrc\": {\"spin\": {\"target\": [\"sq\", \"ref\"]}}"));
        assert!(j.contains("\"Square\": {\"x\": 0"));
    }

    #[test]
    fn get_position_and_clamp_keep_a_shape_inside_walls() {
        let src = "\
p[Square]
r[KeyHeld key=ArrowRight]
go[AddPosition dx=50]
pos[GetPosition]
cx[Clamp min=-100 max=100]
fix[SetPosition]
seq[Sequence]
r --> go
Tick --> fix
p ==> go.target
p ==> pos.target
p ==> fix.target
pos.x ==> cx.x
cx ==> fix.x
";
        let g = checked(src).unwrap();
        let h: Vec<Vec<String>> = (0..6).map(|_| vec!["ArrowRight".to_string()]).collect();
        let xs: Vec<f64> = run_with_input(&g, 6, &h).unwrap().frames.iter().map(|f| f[0].x).collect();
        assert_eq!(xs, vec![50.0, 100.0, 100.0, 100.0, 100.0, 100.0]);
    }

    #[test]
    fn get_position_needs_an_explicit_output_pin() {
        let src = "p[Square]\npos[GetPosition]\nc[Clamp]\np ==> pos.target\npos ==> c.x\n";
        assert!(codes(src).contains(&"HE002"));
        let ok = "p[Square]\npos[GetPosition]\nc[Clamp]\np ==> pos.target\npos.y ==> c.x\n";
        assert!(checked(ok).is_ok());
    }


    #[test]
    fn ident_arg_names_a_shape() {
        let ok = "p[Square]\nmv[AddPosition target=p dx=5]\nTick --> mv\n";
        let g = check(&parse(ok)).expect("ok");
        let tr = run(&g, 3).unwrap();
        assert_eq!(tr.frames[2][0].x, 15.0);
        // 図形でないノードを指す・存在しない・図形以外の値
        let bad1 = "t[Time]\nmv[AddPosition target=t]\nTick --> mv\n";
        assert!(codes(bad1).contains(&"HE003"));
        assert!(codes("mv[AddPosition target=ghost]\nTick --> mv\n").contains(&"HE003"));
        assert!(codes("p[Square]\nmv[AddPosition target=3]\nTick --> mv\n").contains(&"HE003"));
    }

    #[test]
    fn hide_and_overlaps() {
        let src = "a[Rect x=0 y=0 w=10 h=10]\nb[Square x=5 y=0 size=10]\nov[Overlaps a=a b=b]\nc[Branch]\nh[Hide target=b]\nset[SetVariable name=\"hit\" value=1]\nTick --> c\nov ==> c.condition\nc.true --> h\nh --> set\n";
        let g = check(&parse(src)).expect("ok");
        let tr = run(&g, 3).unwrap();
        // a が先、b が後（名前順）。1 フレーム目に重なって隠れる
        assert!(!tr.frames[0][1].visible);
        assert!(tr.frames[0][0].visible);
    }

    #[test]
    fn breakout_smoke() {
        let src = std::fs::read_to_string("examples/breakout.marm").unwrap();
        let g = check(&parse(&src)).expect("ok");
        let tr = run(&g, 400).unwrap();
        let hidden = tr.frames[399].iter().filter(|s| !s.visible).count();
        assert!(hidden >= 1, "ブロックが 1 つも消えていない");
        let ball = tr.shapes.iter().position(|(n, _)| n == "ball").unwrap();
        for f in &tr.frames {
            assert!(f[ball].x.abs() <= 200.0 && f[ball].y.abs() <= 210.0);
        }
    }

    #[test]
    fn grid_and_foreach() {
        // 3 個を 2 列で並べ、全部を右へ 5 動かす
        let src = "g[Rect x=0 y=0 count=3 cols=2 step_x=10 step_y=-10]\nfe[ForEach group=g]\nmv[AddPosition dx=5]\nTick --> fe\nfe.body --> mv\nfe.item ==> mv.target\n";
        let g = check(&parse(src)).expect("ok");
        let tr = run(&g, 2).unwrap();
        let names: Vec<&str> = tr.shapes.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, vec!["g#0", "g#1", "g#2"]);
        let f = &tr.frames[1];
        assert_eq!((f[0].x, f[0].y), (10.0, 0.0));
        assert_eq!((f[1].x, f[1].y), (20.0, 0.0));
        assert_eq!((f[2].x, f[2].y), (10.0, -10.0));
    }

    #[test]
    fn group_needs_foreach() {
        // 複製された図形を直接 target にすると実行時エラー
        let src = "g[Rect count=2]\nmv[AddPosition dx=1 target=g]\nTick --> mv\n";
        let g = check(&parse(src)).expect("ok");
        assert!(run(&g, 1).is_err());
    }

    #[test]
    fn foreach_break() {
        // 3 個のうち最初の 1 個だけ動かして抜ける
        let src = "g[Rect count=3 step_x=10]\nfe[ForEach group=g]\nmv[AddPosition dy=1]\nTick --> fe\nfe.body --> mv\nfe.item ==> mv.target\nmv --> fe.break\n";
        let g = check(&parse(src)).expect("ok");
        let tr = run(&g, 1).unwrap();
        let ys: Vec<f64> = tr.frames[0].iter().map(|s| s.y).collect();
        assert_eq!(ys, vec![1.0, 0.0, 0.0]);
    }

    #[test]
    fn break_outside_loop_is_error() {
        let src = "fe[ForEach group=g]\ng[Rect]\nb[Sequence]\nTick --> b\nb.then_0 --> fe.break\n";
        let g = check(&parse(src)).expect("ok");
        assert!(run(&g, 1).is_err());
        // 存在しないピンは検証で弾く
        assert!(codes("g[Rect]\nfe[ForEach group=g]\nTick --> fe.stop\n").contains(&"HE002"));
    }

    #[test]
    fn literal_edges_feed_implicit_nodes() {
        // Add は宣言なし。定数はリテラルの辺で渡し、結果を四角の x に使う
        let src = "sq[Square]\nmv[SetPosition target=sq y=0]\nTick --> mv\n3 ==> Add.a ; 4 ==> Add.b\nAdd ==> mv.x\n";
        let tr = run(&checked(src).unwrap(), 2).unwrap();
        assert_eq!(tr.frames[1][0].x, 7.0);
    }

    #[test]
    fn default_input_pin_for_literals_and_data_edges() {
        // 既定の入力ピン（SetVariable は value）に、リテラルとデータ辺のどちらも使える
        let src = "sq[Square]\nmv[SetPosition target=sq y=0]\nsetv[SetVariable name=\"k\"]\ngetk[GetVariable name=\"k\"]\nTick --> setv --> mv\n5 ==> setv\ngetk ==> mv.x\n";
        let tr = run(&checked(src).unwrap(), 2).unwrap();
        assert_eq!(tr.frames[1][0].x, 5.0);
        // 既定がない型（Add は a と b がある）はエラー
        assert!(codes("3 ==> Add\n").contains(&"HE002"));
        let src2 = "t[Time]\nsetv[SetVariable name=\"k\"]\nTick --> setv\nt ==> setv\n";
        assert!(checked(src2).is_ok());
    }

    #[test]
    fn anonymous_nodes_run_in_the_host() {
        // 式をその場に書く: (1 + 2) * 4 を四角の x にする。名前を付けるのは四角と SetPosition だけ
        let src = "sq[Square]\nmv[SetPosition target=sq y=0]\nTick --> mv\nAdd[a=1 b=2] ==> Mul[b=4].a ==> mv.x\n";
        let tr = run(&checked(src).unwrap(), 2).unwrap();
        assert_eq!(tr.frames[1][0].x, 12.0);
        // 無名ノードの型が未知なら HE001
        assert!(codes("Nope[a=1] ==> mv.x\nmv[SetPosition]\nTick --> mv\n").contains(&"HE001"));
    }
}
