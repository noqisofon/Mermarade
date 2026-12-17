//! Mermarade v0.1 パーサー。
//!
//! 文法は仕様草案（EBNF と AST）に従う。ノード型・ピン名の意味は一切解釈せず、
//! ノードと辺の集合、診断（エラーと警告）だけを返す。
//!
//! 位置情報の `col` と `end_col` は（終了は `end_line` の `end_col`）、1 始まりの桁（`end_col` は含まない）。
//! 桁は行頭から数えた Unicode スカラー値（コードポイント）の数で、バイト数でも UTF-16 の単位数でもない。
//! タブも 1 桁と数える。

use std::collections::{HashMap, HashSet};

// ---------------------------------------------------------------- AST

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Span {
    pub line: usize,
    pub col: usize,
    /// 終了行（複数行にまたがる宣言では `line` と異なる）
    pub end_line: usize,
    pub end_col: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Int { value: i64, raw: String },
    Float { value: f64, raw: String },
    String(String),
    Bool(bool),
    Ident(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Arg {
    pub path: Vec<String>,
    pub value: Value,
    /// リテラル辺（`42 ==> foo.value`）から来た引数は true。宣言の引数は false
    pub literal: bool,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub name: String,
    /// 宣言されていないノードは `None`。
    pub ty: Option<String>,
    pub declared: bool,
    pub args: Vec<Arg>,
    /// 宣言行。暗黙ノードは最初に参照された位置。
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum EdgeKind {
    Exec,
    Data,
}

/// `pin` はピンのパス（ピン名とメンバ）。ピン名を省略したときは空。
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Endpoint {
    pub node: String,
    pub pin: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Edge {
    pub kind: EdgeKind,
    pub from: Endpoint,
    pub to: Endpoint,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Diagnostic {
    pub code: &'static str,
    pub severity: Severity,
    pub message: String,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Program {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub diagnostics: Vec<Diagnostic>,
}

impl Program {
    pub fn has_errors(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|d| d.severity == Severity::Error)
    }

    /// 位置情報と並び順を除いた、意味だけの表現。順序非依存のテストに使う。
    pub fn semantic_key(&self) -> String {
        let mut nodes: Vec<String> = self
            .nodes
            .iter()
            .map(|n| {
                let mut args: Vec<String> = n
                    .args
                    .iter()
                    .map(|a| format!("{:?}={:?}{}", a.path, a.value, if a.literal { " (literal)" } else { "" }))
                    .collect();
                args.sort();
                format!("{}:{:?}:{}:{:?}", n.name, n.ty, n.declared, args)
            })
            .collect();
        nodes.sort();
        let mut edges: Vec<String> = self
            .edges
            .iter()
            .map(|e| format!("{:?} {:?} {:?}", e.kind, e.from, e.to))
            .collect();
        edges.sort();
        format!("{:?}\n{:?}", nodes, edges)
    }
}

// ---------------------------------------------------------------- 行の解析

enum Stmt {
    Decl {
        name: String,
        name_span: Span,
        ty: String,
        args: Vec<Arg>,
        span: Span,
    },
    Edge {
        kind: EdgeKind,
        from: (Endpoint, Span),
        to: (Endpoint, Span),
        span: Span,
    },
    /// `42 ==> foo.value`。左端がリテラルの辺は、行き先ノードの引数に展開する
    Literal {
        value: Value,
        to: (Endpoint, Span),
        span: Span,
    },
}

struct Cur<'a> {
    /// 論理行。`[ ]` の中で改行をまたぐと、複数の物理行が `\n` でつながる
    b: &'a [u8],
    i: usize,
    /// 論理行の先頭の行番号
    line0: usize,
    /// 各物理行の `b` 内での開始位置
    starts: &'a [usize],
    /// 辺の端に書かれた無名ノードの宣言。その辺の文より先に AST へ入れる
    anon: Vec<Stmt>,
}

/// 行頭から `prefix` の直後までの桁（1 始まり）。UTF-8 の継続バイト
/// （0b10xx_xxxx）以外を数えれば、コードポイントの数になる
fn char_col(prefix: &[u8]) -> usize {
    prefix.iter().filter(|&&c| (c & 0xC0) != 0x80).count() + 1
}

fn is_ident_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_'
}

fn is_ident_char(c: u8) -> bool {
    is_ident_start(c) || c.is_ascii_digit()
}

impl<'a> Cur<'a> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    fn starts_with(&self, s: &[u8]) -> bool {
        self.b[self.i..].starts_with(s)
    }

    /// 空白（スペースとタブ）を読み飛ばす。1文字でも読んだら true。
    fn skip_ws(&mut self) -> bool {
        let start = self.i;
        while matches!(self.peek(), Some(b' ') | Some(b'\t')) {
            self.i += 1;
        }
        self.i > start
    }

    /// `b` 内のバイト位置を（行, 桁）にする。どちらも 1 始まりで、桁は
    /// 行頭からの Unicode スカラー値（コードポイント）の数で数える
    fn line_col(&self, i: usize) -> (usize, usize) {
        let k = self.starts.partition_point(|&s| s <= i).max(1) - 1;
        (self.line0 + k, char_col(&self.b[self.starts[k]..i]))
    }

    fn span_from(&self, start: usize) -> Span {
        let (line, col) = self.line_col(start);
        let (end_line, end_col) = self.line_col(self.i);
        Span { line, col, end_line, end_col }
    }

    /// 空白、改行、`#` コメントを読み飛ばす（`[ ]` と `( )` の中で使う）。
    fn skip_ws_nl(&mut self) -> bool {
        let start = self.i;
        loop {
            match self.peek() {
                Some(b' ') | Some(b'\t') | Some(b'\n') => self.i += 1,
                Some(b'#') => {
                    while !matches!(self.peek(), None | Some(b'\n')) {
                        self.i += 1;
                    }
                }
                _ => break,
            }
        }
        self.i > start
    }

    fn fork(&self, i: usize) -> Cur<'a> {
        Cur { b: self.b, i, line0: self.line0, starts: self.starts, anon: Vec::new() }
    }

    fn err(&self, msg: impl Into<String>) -> Diagnostic {
        let (line, col) = self.line_col(self.i);
        Diagnostic {
            code: "E001",
            severity: Severity::Error,
            message: msg.into(),
            span: Span { line, col, end_line: line, end_col: col + 1 },
        }
    }

    fn ident(&mut self) -> Option<String> {
        match self.peek() {
            Some(c) if is_ident_start(c) => {}
            _ => return None,
        }
        let start = self.i;
        while matches!(self.peek(), Some(c) if is_ident_char(c)) {
            self.i += 1;
        }
        Some(String::from_utf8_lossy(&self.b[start..self.i]).into_owned())
    }

    fn path(&mut self) -> Result<(Vec<String>, Span), Diagnostic> {
        let start = self.i;
        let first = self
            .ident()
            .ok_or_else(|| self.err("識別子が必要（英字か _ で始める）"))?;
        let mut segs = vec![first];
        while self.peek() == Some(b'.') {
            self.i += 1;
            let seg = self
                .ident()
                .ok_or_else(|| self.err("'.' のあとに識別子が必要"))?;
            segs.push(seg);
        }
        Ok((segs, self.span_from(start)))
    }

    /// ノードを指すパス。先頭の識別子は true/false にできない（ピン名には使える）
    fn node_path(&mut self) -> Result<(Vec<String>, Span), Diagnostic> {
        let start = self.i;
        let r = self.path()?;
        if matches!(r.0[0].as_str(), "true" | "false") {
            let (line, col) = self.line_col(start);
            return Err(Diagnostic {
                code: "E001",
                severity: Severity::Error,
                message: format!("'{}' はノード名にできない（ピン名には使える）", r.0[0]),
                span: Span { line, col, end_line: line, end_col: col + r.0[0].len() },
            });
        }
        Ok(r)
    }

    /// 型名の直後から `]` まで、空白で区切られた引数を読む。
    /// 空白には改行と `#` コメントを含み、`a=(b=1 c=2)` は `a.b=1 a.c=2` に展開する。
    fn parse_args(&mut self, bare_first: bool) -> Result<Vec<Arg>, Diagnostic> {
        let mut args: Vec<Arg> = Vec::new();
        let mut first = bare_first;
        loop {
            let had_ws = self.skip_ws_nl();
            match self.peek() {
                Some(b']') => {
                    self.i += 1;
                    break;
                }
                None => return Err(self.err("']' が必要")),
                _ => {
                    if !had_ws && !first {
                        return Err(self.err("引数の前に空白が必要"));
                    }
                    first = false;
                    self.one_arg(&[], &mut args)?;
                }
            }
        }
        Ok(args)
    }

    /// `パス=値` を1つ読む。値が `( ... )` なら、中の引数に接頭辞を付けて展開する。
    fn one_arg(&mut self, prefix: &[String], out: &mut Vec<Arg>) -> Result<(), Diagnostic> {
        let astart = self.i;
        let (apath, _) = self.path()?;
        if self.peek() != Some(b'=') {
            return Err(self.err("'=' が必要（'=' の前後に空白は置けない）"));
        }
        self.i += 1;
        let mut full: Vec<String> = prefix.to_vec();
        full.extend(apath);
        if self.peek() == Some(b'(') {
            self.i += 1;
            let before = out.len();
            let mut first = true;
            loop {
                let had_ws = self.skip_ws_nl();
                match self.peek() {
                    Some(b')') => {
                        self.i += 1;
                        break;
                    }
                    None => return Err(self.err("')' が必要")),
                    _ => {
                        if !had_ws && !first {
                            return Err(self.err("引数の前に空白が必要"));
                        }
                        first = false;
                        self.one_arg(&full, out)?;
                    }
                }
            }
            if out.len() == before {
                return Err(self.err("空の '( )' は書けない"));
            }
        } else {
            let value = self.value()?;
            // 値のあとは空白、コメント、閉じ括弧でなければならない（a=1b=2 を弾く）
            if !matches!(
                self.peek(),
                Some(b' ') | Some(b'\t') | Some(b'\n') | Some(b'#') | Some(b']') | Some(b')')
            ) {
                return Err(self.err("値のあとに空白か ']' が必要"));
            }
            out.push(Arg { path: full, value, literal: false, span: self.span_from(astart) });
        }
        Ok(())
    }

    /// `[` の直後が「パス=」なら、型を省略した無名ノードの引数リスト
    fn anon_ahead(&self) -> bool {
        let mut t = self.fork(self.i + 1);
        t.skip_ws_nl();
        t.path().is_ok() && t.peek() == Some(b'=')
    }

    /// 辺の端を読む。`Add[a=1 b=2]` や `Add[b=2].a` のような無名ノードは、
    /// 型@行:列 という名前の宣言を作って、その辺の端にする。
    fn endpoint(&mut self) -> Result<(Endpoint, Span), Diagnostic> {
        let start = self.i;
        let (path, pspan) = self.node_path()?;
        if path.len() == 1 && self.peek() == Some(b'[') && self.anon_ahead() {
            self.i += 1;
            let args = self.parse_args(true)?;
            let ty = path.into_iter().next().unwrap();
            let (nl, nc) = self.line_col(start);
            let name = format!("{}@{}:{}", ty, nl, nc);
            self.anon.push(Stmt::Decl {
                name: name.clone(),
                name_span: pspan,
                ty,
                args,
                span: self.span_from(start),
            });
            let mut pin = Vec::new();
            if self.peek() == Some(b'.') {
                self.i += 1;
                pin = self.path()?.0;
            }
            return Ok((Endpoint { node: name, pin }, self.span_from(start)));
        }
        Ok((split_endpoint(path), pspan))
    }

    fn value(&mut self) -> Result<Value, Diagnostic> {
        match self.peek() {
            Some(b'"') => self.string().map(Value::String),
            Some(b'-') | Some(b'0'..=b'9') => self.number(),
            Some(c) if is_ident_start(c) => {
                // 最長一致で識別子を読んでから、true/false かどうかを見る
                let id = self.ident().unwrap();
                Ok(match id.as_str() {
                    "true" => Value::Bool(true),
                    "false" => Value::Bool(false),
                    _ => Value::Ident(id),
                })
            }
            _ => Err(self.err("値が必要（数値、文字列、true/false、識別子）")),
        }
    }

    fn number(&mut self) -> Result<Value, Diagnostic> {
        let start = self.i;
        if self.peek() == Some(b'-') {
            self.i += 1;
        }
        if !matches!(self.peek(), Some(b'0'..=b'9')) {
            return Err(self.err("'-' のあとに数字が必要"));
        }
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.i += 1;
        }
        let mut is_float = false;
        if self.peek() == Some(b'.') {
            is_float = true;
            self.i += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.err("'.' のあとに数字が必要"));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.i += 1;
            }
        }
        let raw = String::from_utf8_lossy(&self.b[start..self.i]).into_owned();
        if is_float {
            match raw.parse::<f64>() {
                Ok(v) if v.is_finite() => Ok(Value::Float { value: v, raw }),
                _ => Err(self.err("小数が範囲外")),
            }
        } else {
            match raw.parse::<i64>() {
                Ok(v) => Ok(Value::Int { value: v, raw }),
                Err(_) => Err(self.err("整数が範囲外（i64 に収まらない）")),
            }
        }
    }

    fn string(&mut self) -> Result<String, Diagnostic> {
        self.i += 1; // 開きの "
        let mut out: Vec<u8> = Vec::new();
        loop {
            match self.peek() {
                // 文字列は行をまたげない
                None | Some(b'\n') => return Err(self.err("文字列が閉じていない")),
                Some(b'"') => {
                    self.i += 1;
                    break;
                }
                Some(b'\\') => {
                    self.i += 1;
                    let ch = match self.peek() {
                        Some(b'"') => b'"',
                        Some(b'\\') => b'\\',
                        Some(b'n') => b'\n',
                        Some(b'r') => b'\r',
                        Some(b't') => b'\t',
                        _ => return Err(self.err("不正なエスケープ（使えるのは \\\" \\\\ \\n \\r \\t）")),
                    };
                    out.push(ch);
                    self.i += 1;
                }
                Some(c) => {
                    out.push(c);
                    self.i += 1;
                }
            }
        }
        // 区切りはすべて ASCII なので、元が UTF-8 なら必ず UTF-8 のまま
        Ok(String::from_utf8(out).expect("valid utf-8"))
    }
}

/// 1行を文の列として読む。文は `;` で区切る。辺の文は、左端のノードを省略して
/// 「直前の辺の文の右端のノード」から続けられる（`.pin --> X`、`--> X`、`==> X`）。
/// 直前の文が辺でないとき、または行頭では省略できない。
/// エラーがあれば、そこまでの文を残して、その行の残りは読まない。
fn parse_line(
    b: &[u8],
    line0: usize,
    starts: &[usize],
    out: &mut Vec<Stmt>,
) -> Result<(), Diagnostic> {
    let mut c = Cur { b, i: 0, line0, starts, anon: Vec::new() };
    // 直前の文が辺のとき、その右端のノード名
    let mut prev: Option<String> = None;
    loop {
        c.skip_ws();
        if matches!(c.peek(), None | Some(b'#')) {
            return Ok(());
        }
        if c.peek() == Some(b';') {
            return Err(c.err("文が空（';' の前に文が必要）"));
        }
        let parsed = parse_stmt(&mut c, prev.as_deref());
        // 読めなかった文の無名ノードは捨てる
        let anon = std::mem::take(&mut c.anon);
        let stmt = parsed?;
        out.extend(anon);
        prev = match &stmt {
            Stmt::Edge { to, .. } | Stmt::Literal { to, .. } => Some(to.0.node.clone()),
            Stmt::Decl { .. } => None,
        };
        out.push(stmt);

        c.skip_ws();
        match c.peek() {
            None | Some(b'#') => return Ok(()),
            Some(b';') => {
                c.i += 1; // 末尾の ';' は許す
            }
            _ if c.starts_with(b"-->") || c.starts_with(b"==>") => {
                // `A --> B --> C` は `A --> B ; --> C` の略記。次の文が左端を省略した辺になる
            }
            _ => return Err(c.err("行末か ';' が必要")),
        }
    }
}

fn parse_stmt(c: &mut Cur, prev: Option<&str>) -> Result<Stmt, Diagnostic> {
    let start = c.i;
    let need_prev = |c: &Cur| -> Result<String, Diagnostic> {
        prev.map(|p| p.to_string())
            .ok_or_else(|| c.err("左端を省略できるのは、直前の文が辺のときだけ"))
    };

    // 左端のノードを省略した辺: `--> X`、`==> X`、`.pin --> X`
    let from: Option<(Endpoint, Span)> = if c.starts_with(b"-->") || c.starts_with(b"==>") {
        let node = need_prev(c)?;
        Some((Endpoint { node, pin: Vec::new() }, c.span_from(start)))
    } else if c.peek() == Some(b'.') {
        let node = need_prev(c)?;
        c.i += 1;
        let (segs, _) = c.path()?;
        Some((Endpoint { node, pin: segs }, c.span_from(start)))
    } else {
        None
    };

    if let Some(from) = from {
        c.skip_ws();
        return finish_edge(c, start, from);
    }

    // 左端がリテラルの辺: `42 ==> foo.value`
    let is_bool_word = |c: &Cur| {
        [&b"true"[..], &b"false"[..]].iter().any(|w| {
            c.starts_with(w) && !matches!(c.b.get(c.i + w.len()).copied(), Some(x) if is_ident_char(x))
        })
    };
    if matches!(c.peek(), Some(b'0'..=b'9') | Some(b'-') | Some(b'"')) || is_bool_word(c) {
        let value = c.value()?;
        c.skip_ws();
        if !c.starts_with(b"==>") {
            return Err(c.err("リテラルは '==>' の左端にだけ書ける"));
        }
        c.i += 3;
        c.skip_ws();
        let to = c.endpoint()?;
        return Ok(Stmt::Literal {
            value,
            to,
            span: c.span_from(start),
        });
    }

    // 左端が無名ノード: `Add[a=1 b=2] ==> Show`
    let save = c.i;
    if let Ok((p, _)) = c.path() {
        if p.len() == 1 && c.peek() == Some(b'[') && c.anon_ahead() {
            c.i = save;
            let from = c.endpoint()?;
            return finish_edge(c, start, from);
        }
    }
    c.i = save;

    let (path, pspan) = c.node_path()?;
    if c.peek() == Some(b'[') {
        // ノード宣言: 名前と '[' の間に空白は置けない
        if path.len() != 1 {
            return Err(Diagnostic {
                code: "E001",
                severity: Severity::Error,
                message: "ノード名にピンは付けられない".into(),
                span: pspan,
            });
        }
        c.i += 1;
        c.skip_ws_nl();
        let ty = c.ident().ok_or_else(|| c.err("ノード型が必要"))?;
        let args = c.parse_args(false)?;
        Ok(Stmt::Decl {
            name: path.into_iter().next().unwrap(),
            name_span: pspan,
            ty,
            args,
            span: c.span_from(start),
        })
    } else {
        c.skip_ws();
        finish_edge(c, start, (split_endpoint(path), pspan))
    }
}

/// 左端を読み終えたところから、矢印と右端を読む。
fn finish_edge(c: &mut Cur, start: usize, from: (Endpoint, Span)) -> Result<Stmt, Diagnostic> {
    c.skip_ws();
    let kind = if c.starts_with(b"-->") {
        EdgeKind::Exec
    } else if c.starts_with(b"==>") {
        EdgeKind::Data
    } else {
        return Err(c.err("'-->'、'==>'、'[' のどれかが必要"));
    };
    c.i += 3;
    c.skip_ws();
    let to = c.endpoint()?;
    Ok(Stmt::Edge {
        kind,
        from,
        to,
        span: c.span_from(start),
    })
}

fn split_endpoint(mut path: Vec<String>) -> Endpoint {
    let rest = path.split_off(1);
    Endpoint {
        node: path.pop().unwrap(),
        pin: rest,
    }
}

/// 行を読んだあとの `[` の深さ。文字列とコメントの中は数えない。
fn bracket_depth(line: &str, mut depth: usize) -> usize {
    let b = line.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            b'#' => break,
            b'[' => depth += 1,
            b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
        i += 1;
    }
    depth
}

/// `[ ]` の中の続きの行として読んでよいか。空行、コメント、`]`、`パス=` で始まる行だけ。
/// 閉じ忘れの `[` が、あとの普通の行まで飲み込まないための歯止め。
fn is_continuation(line: &str) -> bool {
    let t = line.trim_start_matches([' ', '\t']);
    if t.is_empty() || t.starts_with('#') || t.starts_with(']') || t.starts_with(')') {
        return true;
    }
    let b = t.as_bytes();
    // パスも型名も識別子で始まる。数字で始まる行（`123`）は続きの行にしない
    if !is_ident_start(b[0]) {
        return false;
    }
    let mut i = 0;
    while i < b.len() && (is_ident_char(b[i]) || b[i] == b'.') {
        i += 1;
    }
    if i == 0 {
        return false;
    }
    // `パス=` で始まる行、または型名だけの行（`[` の直後で改行したとき）
    let rest = t[i..].trim_start_matches([' ', '\t']);
    b.get(i) == Some(&b'=') || rest.is_empty() || rest.starts_with('#')
}

/// E003 のメッセージ。空のパスは既定の入力ピンへの引数（`42 ==> foo`）
fn dup_arg_message(path: &[String]) -> String {
    if path.is_empty() {
        "既定の入力ピンへの引数が重複している".into()
    } else {
        format!("引数 '{}' が重複している", path.join("."))
    }
}

// ---------------------------------------------------------------- プログラム全体

/// ソースを解析する。エラーがあっても、読めた行はできるだけ AST に残す。
pub fn parse(src: &str) -> Program {
    let mut nodes: Vec<Node> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut edges: Vec<Edge> = Vec::new();
    let mut seen_edges: HashSet<(EdgeKind, Endpoint, Endpoint)> = HashSet::new();
    let mut diags: Vec<Diagnostic> = Vec::new();

    fn reference(
        nodes: &mut Vec<Node>,
        index: &mut HashMap<String, usize>,
        name: &str,
        span: Span,
    ) {
        if !index.contains_key(name) {
            index.insert(name.to_string(), nodes.len());
            nodes.push(Node {
                name: name.to_string(),
                ty: None,
                declared: false,
                args: Vec::new(),
                span,
            });
        }
    }

    let phys: Vec<&str> = src.lines().collect();
    let mut n = 0;
    while n < phys.len() {
        let lineno = n + 1;
        // `[` が閉じていなければ、続きの行を同じ文の一部として読む
        let mut text = String::from(phys[n]);
        let mut starts = vec![0usize];
        let mut depth = bracket_depth(phys[n], 0);
        while depth > 0 && n + 1 < phys.len() && is_continuation(phys[n + 1]) {
            n += 1;
            text.push('\n');
            starts.push(text.len());
            text.push_str(phys[n]);
            depth = bracket_depth(phys[n], depth);
        }
        n += 1;
        let mut stmts: Vec<Stmt> = Vec::new();
        if let Err(d) = parse_line(text.as_bytes(), lineno, &starts, &mut stmts) {
            diags.push(d);
        }
        for stmt in stmts {
            match stmt {
            Stmt::Decl {
                name,
                name_span,
                ty,
                args,
                span,
            } => {
                // E003: 同じ宣言の中の引数パス重複
                let mut kept: Vec<Arg> = Vec::new();
                for a in args {
                    if kept.iter().any(|k| k.path == a.path) {
                        diags.push(Diagnostic {
                            code: "E003",
                            severity: Severity::Error,
                            message: dup_arg_message(&a.path),
                            span: a.span,
                        });
                    } else {
                        kept.push(a);
                    }
                }
                match index.get(&name).copied() {
                    Some(i) if nodes[i].declared => {
                        diags.push(Diagnostic {
                            code: "E002",
                            severity: Severity::Error,
                            message: format!(
                                "ノード '{}' はすでに {} 行目で宣言されている",
                                name, nodes[i].span.line
                            ),
                            span: name_span,
                        });
                    }
                    Some(i) => {
                        // 先に辺で参照されていた暗黙ノードを、宣言で置き換える。
                        // リテラルの辺から積まれた引数は残し、宣言の引数と重なればエラー
                        let mut merged = std::mem::take(&mut nodes[i].args);
                        for a in kept {
                            if merged.iter().any(|k| k.path == a.path) {
                                diags.push(Diagnostic {
                                    code: "E003",
                                    severity: Severity::Error,
                                    message: dup_arg_message(&a.path),
                                    span: a.span,
                                });
                            } else {
                                merged.push(a);
                            }
                        }
                        nodes[i] = Node {
                            name,
                            ty: Some(ty),
                            declared: true,
                            args: merged,
                            span,
                        };
                    }
                    None => {
                        index.insert(name.clone(), nodes.len());
                        nodes.push(Node {
                            name,
                            ty: Some(ty),
                            declared: true,
                            args: kept,
                            span,
                        });
                    }
                }
            }
            Stmt::Literal { value, to, span } => {
                reference(&mut nodes, &mut index, &to.0.node, to.1);
                let i = index[&to.0.node];
                if nodes[i].args.iter().any(|k| k.path == to.0.pin) {
                    diags.push(Diagnostic {
                        code: "E003",
                        severity: Severity::Error,
                        message: dup_arg_message(&to.0.pin),
                        span,
                    });
                } else {
                    nodes[i].args.push(Arg {
                        path: to.0.pin,
                        value,
                        literal: true,
                        span,
                    });
                }
            }
            Stmt::Edge {
                kind,
                from,
                to,
                span,
            } => {
                reference(&mut nodes, &mut index, &from.0.node, from.1);
                reference(&mut nodes, &mut index, &to.0.node, to.1);
                let key = (kind, from.0.clone(), to.0.clone());
                if !seen_edges.insert(key) {
                    // W001: 完全に同じ辺は1本にまとめる
                    diags.push(Diagnostic {
                        code: "W001",
                        severity: Severity::Warning,
                        message: "同じ辺が重複している（1本にまとめた）".into(),
                        span,
                    });
                } else {
                    edges.push(Edge {
                        kind,
                        from: from.0,
                        to: to.0,
                        span,
                    });
                }
            }
            }
        }
    }

    // E004: 同じ入力パスに、データ辺とリテラル辺が合わせて2本以上。
    // 宣言の引数は数えない（データ辺が勝つ）。最初の1本より後のものすべてに付ける
    let mut into: Vec<(Endpoint, Span, &'static str)> = Vec::new();
    for n in &nodes {
        for a in n.args.iter().filter(|a| a.literal) {
            into.push((Endpoint { node: n.name.clone(), pin: a.path.clone() }, a.span, "リテラル辺"));
        }
    }
    for e in edges.iter().filter(|e| e.kind == EdgeKind::Data) {
        into.push((e.to.clone(), e.span, "データ辺"));
    }
    into.sort_by_key(|(_, s, _)| (s.line, s.col));
    let mut first_into: HashMap<&Endpoint, (usize, &'static str)> = HashMap::new();
    for (to, span, what) in &into {
        match first_into.get(to) {
            None => {
                first_into.insert(to, (span.line, what));
            }
            Some((first_line, first_what)) => diags.push(Diagnostic {
                code: "E004",
                severity: Severity::Error,
                message: format!(
                    "入力 '{}' にはすでに {} 行目の{}がある",
                    display_endpoint(to),
                    first_line,
                    first_what
                ),
                span: *span,
            }),
        }
    }

    diags.sort_by_key(|d| (d.span.line, d.span.col, d.code));
    Program {
        nodes,
        edges,
        diagnostics: diags,
    }
}

fn display_endpoint(e: &Endpoint) -> String {
    if e.pin.is_empty() {
        e.node.clone()
    } else {
        format!("{}.{}", e.node, e.pin.join("."))
    }
}

// ---------------------------------------------------------------- JSON 出力

pub(crate) fn j_str(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for ch in s.chars() {
        match ch {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn j_path(p: &[String]) -> String {
    format!("[{}]", p.iter().map(|s| j_str(s)).collect::<Vec<_>>().join(", "))
}

fn j_span(s: &Span) -> String {
    format!(
        "{{\"line\": {}, \"col\": {}, \"endLine\": {}, \"endCol\": {}}}",
        s.line, s.col, s.end_line, s.end_col
    )
}

fn j_value(v: &Value) -> String {
    match v {
        Value::Int { value, raw } => {
            format!("{{\"kind\": \"int\", \"value\": {}, \"raw\": {}}}", value, j_str(raw))
        }
        Value::Float { value, raw } => {
            format!("{{\"kind\": \"float\", \"value\": {:?}, \"raw\": {}}}", value, j_str(raw))
        }
        Value::String(s) => format!("{{\"kind\": \"string\", \"value\": {}}}", j_str(s)),
        Value::Bool(b) => format!("{{\"kind\": \"bool\", \"value\": {}}}", b),
        Value::Ident(n) => format!("{{\"kind\": \"ident\", \"name\": {}}}", j_str(n)),
    }
}

fn j_endpoint(e: &Endpoint) -> String {
    format!("{{\"node\": {}, \"pin\": {}}}", j_str(&e.node), j_path(&e.pin))
}

/// AST を JSON 文字列にする。依存クレートなしの手書き。
pub fn to_json(p: &Program) -> String {
    let mut o = String::from("{\n  \"nodes\": [");
    for (i, n) in p.nodes.iter().enumerate() {
        o.push_str(if i == 0 { "\n    " } else { ",\n    " });
        let args = n
            .args
            .iter()
            .map(|a| {
                format!(
                    "{{\"path\": {}, \"value\": {}, \"literal\": {}, \"span\": {}}}",
                    j_path(&a.path),
                    j_value(&a.value),
                    a.literal,
                    j_span(&a.span)
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        o.push_str(&format!(
            "{{\"name\": {}, \"type\": {}, \"declared\": {}, \"args\": [{}], \"span\": {}}}",
            j_str(&n.name),
            n.ty.as_deref().map(j_str).unwrap_or_else(|| "null".into()),
            n.declared,
            args,
            j_span(&n.span)
        ));
    }
    o.push_str(if p.nodes.is_empty() { "],\n" } else { "\n  ],\n" });

    o.push_str("  \"edges\": [");
    for (i, e) in p.edges.iter().enumerate() {
        o.push_str(if i == 0 { "\n    " } else { ",\n    " });
        o.push_str(&format!(
            "{{\"kind\": \"{}\", \"from\": {}, \"to\": {}, \"span\": {}}}",
            match e.kind {
                EdgeKind::Exec => "exec",
                EdgeKind::Data => "data",
            },
            j_endpoint(&e.from),
            j_endpoint(&e.to),
            j_span(&e.span)
        ));
    }
    o.push_str(if p.edges.is_empty() { "],\n" } else { "\n  ],\n" });

    o.push_str("  \"diagnostics\": [");
    for (i, d) in p.diagnostics.iter().enumerate() {
        o.push_str(if i == 0 { "\n    " } else { ",\n    " });
        o.push_str(&format!(
            "{{\"code\": \"{}\", \"severity\": \"{}\", \"message\": {}, \"span\": {}}}",
            d.code,
            match d.severity {
                Severity::Error => "error",
                Severity::Warning => "warning",
            },
            j_str(&d.message),
            j_span(&d.span)
        ));
    }
    o.push_str(if p.diagnostics.is_empty() { "]\n}" } else { "\n  ]\n}" });
    o
}

pub mod host;
pub mod viewer;

// ---------------------------------------------------------------- テスト

#[cfg(test)]
mod tests {
    use super::*;

    const EX1: &str = "Tick --> rot\nrot[AddActorLocalRotation delta_rotation.yaw=2]\n";
    const EX2: &str =
        "Tick --> rot\nrot[AddActorLocalRotation]\ndelta[Rotator yaw=2]\ndelta ==> rot.delta_rotation\n";
    const EX3: &str = "Tick --> branch\nbranch[Branch]\nflag[GetVariable name=\"can_rotate\"]\nflag.value ==> branch.condition\nbranch.true --> rot\nrot[AddActorLocalRotation delta_rotation.yaw=2]\n";

    fn node<'a>(p: &'a Program, name: &str) -> &'a Node {
        p.nodes.iter().find(|n| n.name == name).unwrap()
    }

    fn codes(p: &Program) -> Vec<&'static str> {
        p.diagnostics.iter().map(|d| d.code).collect()
    }

    fn ep(node: &str, pin: &[&str]) -> Endpoint {
        Endpoint {
            node: node.into(),
            pin: pin.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn example1_minimal_rotation() {
        let p = parse(EX1);
        assert!(p.diagnostics.is_empty(), "{:?}", p.diagnostics);
        assert_eq!(p.nodes.len(), 2);
        let tick = node(&p, "Tick");
        assert_eq!((tick.ty.clone(), tick.declared), (None, false));
        let rot = node(&p, "rot");
        assert_eq!(rot.ty.as_deref(), Some("AddActorLocalRotation"));
        assert_eq!(rot.args[0].path, vec!["delta_rotation", "yaw"]);
        assert_eq!(
            rot.args[0].value,
            Value::Int { value: 2, raw: "2".into() }
        );
        assert_eq!(p.edges.len(), 1);
        assert_eq!(p.edges[0].kind, EdgeKind::Exec);
        assert_eq!(p.edges[0].from, ep("Tick", &[]));
    }

    #[test]
    fn example2_data_edge_with_omitted_output_pin() {
        let p = parse(EX2);
        assert!(p.diagnostics.is_empty(), "{:?}", p.diagnostics);
        let data = p.edges.iter().find(|e| e.kind == EdgeKind::Data).unwrap();
        assert_eq!(data.from, ep("delta", &[]));
        assert_eq!(data.to, ep("rot", &["delta_rotation"]));
        assert_eq!(node(&p, "rot").args.len(), 0);
    }

    #[test]
    fn example3_branch_and_true_as_pin_name() {
        let p = parse(EX3);
        assert!(p.diagnostics.is_empty(), "{:?}", p.diagnostics);
        assert!(p
            .edges
            .iter()
            .any(|e| e.kind == EdgeKind::Exec
                && e.from == ep("branch", &["true"])
                && e.to == ep("rot", &[])));
        assert_eq!(
            node(&p, "flag").args[0].value,
            Value::String("can_rotate".into())
        );
    }

    #[test]
    fn line_order_does_not_matter() {
        for src in [EX1, EX2, EX3] {
            let lines: Vec<&str> = src.lines().collect();
            let base = parse(src).semantic_key();
            let mut rev = lines.clone();
            rev.reverse();
            assert_eq!(parse(&rev.join("\n")).semantic_key(), base);
            for k in 1..lines.len() {
                let mut rot = lines.clone();
                rot.rotate_left(k);
                assert_eq!(parse(&rot.join("\n")).semantic_key(), base, "rotate {k}");
            }
        }
    }

    #[test]
    fn implicit_node_is_upgraded_by_later_declaration() {
        let p = parse("a --> b\nb[T x=1]\n");
        assert_eq!(p.nodes.len(), 2);
        assert!(node(&p, "b").declared);
        assert_eq!(node(&p, "b").args.len(), 1);
    }

    #[test]
    fn e002_duplicate_declaration() {
        let p = parse("rot[A]\nrot[B]\n");
        assert_eq!(codes(&p), vec!["E002"]);
        assert_eq!(p.diagnostics[0].span.line, 2);
        assert_eq!(node(&p, "rot").ty.as_deref(), Some("A")); // 最初の宣言を残す
    }

    #[test]
    fn e003_duplicate_argument_path() {
        let p = parse("n[T a.b=1 a.b=2 a.c=3]\n");
        assert_eq!(codes(&p), vec!["E003"]);
        assert_eq!(node(&p, "n").args.len(), 2);
    }

    #[test]
    fn e004_two_data_edges_into_same_input() {
        let p = parse("a ==> c.x\nb ==> c.x\n");
        assert_eq!(codes(&p), vec!["E004"]);
        assert_eq!(p.diagnostics[0].span.line, 2);
        // 部分的に重なるだけなら、パーサーは何も言わない（ホストが決める）
        let q = parse("a ==> c.x\nb ==> c.x.y\n");
        assert!(q.diagnostics.is_empty());
    }

    #[test]
    fn e004_literal_edge_and_data_edge_into_same_input() {
        // リテラル辺もデータ辺と同じく数える。診断は後の行にだけ付き、先の行を示す
        let p = parse("42 ==> Add.a\nfoo ==> Add.a\n");
        assert_eq!(codes(&p), vec!["E004"]);
        assert_eq!(p.diagnostics[0].span.line, 2);
        assert!(p.diagnostics[0].message.contains("1 行目のリテラル辺"), "{}", p.diagnostics[0].message);
        // 順序が逆でも後の行に付く
        let q = parse("foo ==> Add.a\n42 ==> Add.a\n");
        assert_eq!(codes(&q), vec!["E004"]);
        assert_eq!(q.diagnostics[0].span.line, 2);
        assert!(q.diagnostics[0].message.contains("1 行目のデータ辺"), "{}", q.diagnostics[0].message);
        // 同じ行なら桁で前後を決める
        let r = parse("foo ==> Add.a ; 42 ==> Add.a\n");
        assert_eq!(codes(&r), vec!["E004"]);
        assert_eq!(r.diagnostics[0].span.col, 17);
        // ピンを省略した同士も、パスが同じ（空）なので衝突する
        assert_eq!(codes(&parse("42 ==> s\nfoo ==> s\n")), vec!["E004"]);
        // 2本目以降はすべて最初の行を示す
        let m = parse("1 ==> c.x\na ==> c.x\nb ==> c.x\n");
        assert_eq!(codes(&m), vec!["E004", "E004"]);
        assert!(m.diagnostics.iter().all(|d| d.message.contains("1 行目")));
    }

    #[test]
    fn declared_argument_and_data_edge_do_not_collide() {
        // 宣言の引数はデータ辺に負ける（エラーにしない）
        let p = parse("a[Add a=1]\nfoo ==> a.a\n");
        assert!(p.diagnostics.is_empty(), "{:?}", p.diagnostics);
    }

    #[test]
    fn literal_flag_marks_arguments_from_literal_edges() {
        let p = parse("a[Add a=1]\n2 ==> a.b\n");
        let a = node(&p, "a");
        assert!(!a.args.iter().find(|x| x.path == ["a"]).unwrap().literal);
        assert!(a.args.iter().find(|x| x.path == ["b"]).unwrap().literal);
        assert!(to_json(&p).contains("\"literal\": true"));
        // literal の有無は意味に含まれる
        assert_ne!(parse("a[Add b=2]\n").semantic_key(), parse("a[Add]\n2 ==> a.b\n").semantic_key());
    }

    #[test]
    fn w001_duplicate_edge_is_merged() {
        let p = parse("a --> b\na --> b\na ==> b\n");
        assert_eq!(codes(&p), vec!["W001"]);
        assert_eq!(p.edges.len(), 2); // 実行辺とデータ辺は別物
        assert!(!p.has_errors());
    }

    #[test]
    fn e001_syntax_errors() {
        for bad in [
            "rot [T]",               // 名前と [ の間の空白
            "rot[T",                 // ] がない
            "rot[T a=1b=2]",         // 値のあとに空白がない
            "rot[T a = 1]",          // = の前後の空白
            "rot[T a=\"abc]",        // 文字列が閉じていない
            "rot[T a=\"\\q\"]",      // 不正なエスケープ
            "rot[T a=-]",            // - だけ
            "rot[T a=1.]",           // 小数点だけ
            "rot[T a=99999999999999999999]", // i64 の範囲外
            "ノード --> b",          // ASCII 以外の識別子
            "a.b[T]",                // ピン付きの宣言
            "a --> ",                // 終点がない
            "a -> b",                // 記号が違う
            "a --> b extra",         // 行末の余分な文字
            "a.\n",                  // . のあとに識別子がない
            "--> b",                 // 行頭では左端を省略できない
            ".x --> b",              // 同上
            "a[T] ; --> b",          // 直前が宣言なので省略できない
            "a --> b ; ; c --> d",   // 空の文
            "a --> b ; .",           // . のあとに識別子がない
            "a --> b c",             // 文のあとに ; も矢印もない
        ] {
            let p = parse(bad);
            assert_eq!(codes(&p), vec!["E001"], "input: {bad:?}");
        }
    }

    #[test]
    fn error_in_one_line_does_not_stop_the_rest() {
        let p = parse("a --> b\nthis is bad\nc --> d\n");
        assert_eq!(codes(&p), vec!["E001"]);
        assert_eq!(p.diagnostics[0].span.line, 2);
        assert_eq!(p.edges.len(), 2);
    }

    #[test]
    fn values() {
        let p = parse("n[T a=-10 b=0.5 c=true d=false e=self f=trueish g=\"x y\" h=\"q\\\"\\\\\\n\"]\n");
        assert!(p.diagnostics.is_empty(), "{:?}", p.diagnostics);
        let v: Vec<&Value> = node(&p, "n").args.iter().map(|a| &a.value).collect();
        assert_eq!(*v[0], Value::Int { value: -10, raw: "-10".into() });
        assert_eq!(*v[1], Value::Float { value: 0.5, raw: "0.5".into() });
        assert_eq!(*v[2], Value::Bool(true));
        assert_eq!(*v[3], Value::Bool(false));
        assert_eq!(*v[4], Value::Ident("self".into()));
        assert_eq!(*v[5], Value::Ident("trueish".into())); // 最長一致
        assert_eq!(*v[6], Value::String("x y".into()));
        assert_eq!(*v[7], Value::String("q\"\\\n".into()));
    }

    #[test]
    fn comments_whitespace_and_crlf() {
        let src = "# ゲームのロジック\r\n\r\n  a-->b  # 日本語のコメント\r\n\tn[T s=\"# not a comment\"]# 末尾\r\n";
        let p = parse(src);
        assert!(p.diagnostics.is_empty(), "{:?}", p.diagnostics);
        assert_eq!(p.edges.len(), 1);
        assert_eq!(
            node(&p, "n").args[0].value,
            Value::String("# not a comment".into())
        );
    }

    #[test]
    fn non_ascii_inside_string_is_kept() {
        let p = parse("n[T s=\"こんにちは\"]\n");
        assert!(p.diagnostics.is_empty());
        assert_eq!(node(&p, "n").args[0].value, Value::String("こんにちは".into()));
    }

    #[test]
    fn json_output_is_stable_for_example1() {
        let json = to_json(&parse(EX1));
        assert!(json.contains("\"name\": \"Tick\", \"type\": null, \"declared\": false"));
        assert!(json.contains("\"path\": [\"delta_rotation\", \"yaw\"]"));
        assert!(json.contains("\"kind\": \"exec\""));
        assert!(json.contains("\"diagnostics\": []"));
    }

    fn edge_list(p: &Program) -> Vec<String> {
        p.edges
            .iter()
            .map(|e| {
                let k = if e.kind == EdgeKind::Exec { "-->" } else { "==>" };
                format!("{}.{} {} {}.{}", e.from.node, e.from.pin.join("."), k, e.to.node, e.to.pin.join("."))
            })
            .collect()
    }

    #[test]
    fn semicolon_with_leading_dot_continues_from_previous_target() {
        let p = parse("A --> B.honi ; .piyo --> C.puyo\n");
        assert!(p.diagnostics.is_empty(), "{:?}", p.diagnostics);
        assert_eq!(edge_list(&p), vec!["A. --> B.honi", "B.piyo --> C.puyo"]);
    }

    #[test]
    fn plain_chain_is_sugar_for_semicolon_continuation() {
        let chain = parse("A --> B --> C ==> D.x\n");
        let long = parse("A --> B ; --> C ; ==> D.x\n");
        assert!(chain.diagnostics.is_empty());
        assert_eq!(edge_list(&chain), vec!["A. --> B.", "B. --> C.", "C. ==> D.x"]);
        assert_eq!(chain.semantic_key(), long.semantic_key());
    }

    #[test]
    fn chain_spans_point_at_each_segment() {
        let p = parse("A --> B --> C\n");
        assert_eq!((p.edges[0].span.col, p.edges[0].span.end_col), (1, 8));
        assert_eq!((p.edges[1].span.col, p.edges[1].span.end_col), (9, 14));
    }

    #[test]
    fn semicolon_separates_independent_statements() {
        let p = parse("a[T] ; b[U x=1] ; a --> b ;\n# 末尾の ; は許す\n");
        assert!(p.diagnostics.is_empty(), "{:?}", p.diagnostics);
        assert_eq!(p.nodes.len(), 2);
        assert_eq!(p.edges.len(), 1);
        // 文字列の中の ; は区切りではない
        let q = parse("a[T s=\"x;y\"]\n");
        assert!(q.diagnostics.is_empty());
    }

    #[test]
    fn error_keeps_statements_before_it_on_the_line() {
        let p = parse("a --> b ; oops ; c --> d\n");
        assert_eq!(codes(&p), vec!["E001"]);
        assert_eq!(p.edges.len(), 1); // a --> b だけ残る。以降の同じ行は読まない
    }

    #[test]
    fn literal_source_becomes_an_argument() {
        let p = parse("foo[Variable]\n42 ==> foo.value ==> Add.a\n");
        assert!(p.diagnostics.is_empty(), "{:?}", p.diagnostics);
        let foo = node(&p, "foo");
        assert_eq!(foo.args.len(), 1);
        assert_eq!(foo.args[0].path, vec!["value".to_string()]);
        assert!(matches!(foo.args[0].value, Value::Int { value: 42, .. }));
        assert_eq!(edge_list(&p), vec!["foo. ==> Add.a"]);
    }

    #[test]
    fn literal_gives_arguments_to_implicit_nodes() {
        let p = parse("1.5 ==> Add.a ; \"x\" ==> Add.s ; true ==> Add.flag\n");
        assert!(p.diagnostics.is_empty(), "{:?}", p.diagnostics);
        let add = node(&p, "Add");
        assert!(!add.declared);
        assert_eq!(add.args.len(), 3);
        assert!(matches!(add.args[0].value, Value::Float { value, .. } if value == 1.5));
        assert!(matches!(add.args[2].value, Value::Bool(true)));
    }

    #[test]
    fn literal_arg_survives_later_declaration_and_detects_duplicates() {
        let p = parse("42 ==> foo.value\nfoo[Variable x=1]\n");
        assert!(p.diagnostics.is_empty());
        let foo = node(&p, "foo");
        assert!(foo.declared);
        assert_eq!(foo.args.len(), 2);
        // 順序は意味を持たない
        let q = parse("foo[Variable x=1]\n42 ==> foo.value\n");
        assert_eq!(p.semantic_key(), q.semantic_key());
        // 宣言の引数と重なる、リテラルどうしが重なる
        assert_eq!(codes(&parse("foo[Variable value=1]\n42 ==> foo.value\n")), vec!["E003"]);
        assert_eq!(codes(&parse("42 ==> foo.value\nfoo[Variable value=1]\n")), vec!["E003"]);
        assert_eq!(codes(&parse("1 ==> foo.v ; 2 ==> foo.v\n")), vec!["E003"]);
    }

    #[test]
    fn literal_edge_errors() {
        for bad in [
            "42 --> foo.value",    // 実行辺には書けない
            "42",                  // 矢印がない
            "42 ==> ",             // 行き先がない
        ] {
            assert_eq!(codes(&parse(bad)), vec!["E001"], "input: {bad:?}");
        }
        // ピンを省略すると、引数のパスは空（既定の入力ピン）になる
        let q = parse("42 ==> foo\n");
        assert!(q.diagnostics.is_empty(), "{:?}", q.diagnostics);
        assert!(node(&q, "foo").args[0].path.is_empty());
        // trueish は普通の識別子
        let p = parse("trueish ==> c.z\nbranch.true --> r\n");
        assert!(p.diagnostics.is_empty(), "{:?}", p.diagnostics);
        assert_eq!(p.edges.len(), 2);
    }

    #[test]
    fn true_and_false_cannot_be_node_names() {
        for bad in ["true.x ==> b.y", "A --> true", "A ==> false.x", "true[Foo]", "x --> true[a=1]"] {
            assert_eq!(codes(&parse(bad)), vec!["E001"], "input: {bad:?}");
        }
        // ピン名と値の位置では使える
        let p = parse("b.true --> r\nn[Foo flag=true x.false=1]\n");
        assert!(p.diagnostics.is_empty(), "{:?}", p.diagnostics);
    }

    #[test]
    fn declaration_may_span_lines_with_comments() {
        let src = "rot[AddRotation\n  deg=2   # 角度\n  \n  speed=3\n]\nTick --> rot\n";
        let p = parse(src);
        assert!(p.diagnostics.is_empty(), "{:?}", p.diagnostics);
        let n = node(&p, "rot");
        assert_eq!(n.args.len(), 2);
        assert_eq!(n.span.line, 1);
        assert_eq!(n.span.col, 1);
        // 次の行の文は、行番号が正しく数えられている
        let e = &p.edges[0];
        assert_eq!(e.span.line, 6);
        // 型だけの行で始めて、`[` の直後で改行してもよい
        assert!(parse("n[\n  Foo\n  a=1\n]\n").diagnostics.is_empty());
    }

    #[test]
    fn anonymous_node_may_span_lines_and_is_named_by_its_start() {
        let p = parse("x ==> Add[\n  b=2 # 定数\n].a ==> y.v\n");
        assert!(p.diagnostics.is_empty(), "{:?}", p.diagnostics);
        assert!(p.nodes.iter().any(|n| n.name == "Add@1:7"), "{:?}", p.nodes.iter().map(|n| &n.name).collect::<Vec<_>>());
        let add = node(&p, "Add@1:7");
        assert_eq!(add.args.len(), 1);
    }

    #[test]
    fn unclosed_bracket_does_not_swallow_following_lines() {
        let p = parse("rot[Foo\nTick --> rot\nb ==> c.x\n");
        assert_eq!(codes(&p), vec!["E001"]);
        assert_eq!(p.diagnostics[0].span.line, 1);
        assert_eq!(p.edges.len(), 2);
    }

    #[test]
    fn error_position_inside_multiline_declaration() {
        let p = parse("rot[Foo\n  a=1\n  b=@\n]\n");
        assert_eq!(codes(&p), vec!["E001"]);
        assert_eq!(p.diagnostics[0].span.line, 3);
    }

    #[test]
    fn multiline_span_has_end_line_and_leaf_args_keep_their_own_span() {
        let p = parse("r[Rot # c\n  d=(yaw=2\n    pitch=0)\n]\n");
        assert!(p.diagnostics.is_empty(), "{:?}", p.diagnostics);
        let n = node(&p, "r");
        assert_eq!((n.span.line, n.span.end_line), (1, 4));
        // 展開後の引数は、元の `yaw=2` の位置を指す
        let yaw = &n.args[0];
        assert_eq!((yaw.span.line, yaw.span.col, yaw.span.end_line), (2, 6, 2));
        assert_eq!(n.args[1].span.line, 3);
    }

    #[test]
    fn literal_chain_and_arrow_spacing() {
        let p = parse("1 ==> foo ==> bar.x\nfoo-->bar\nfoo   -->   baz\n");
        assert!(p.diagnostics.is_empty(), "{:?}", p.diagnostics);
        assert_eq!(node(&p, "foo").args.len(), 1);
        assert_eq!(p.edges.len(), 3);
        // リテラルと宣言の引数の衝突も E003
        let q = parse("10 ==> rot.d\nrot[Rot d=20]\n");
        assert_eq!(codes(&q), vec!["E003"]);
    }

    #[test]
    fn struct_args_expand_to_paths() {
        let p = parse("r[Rot delta=(yaw=2 pitch=0 sub=(a=1 b=\"s\")) k.m=3]\n");
        assert!(p.diagnostics.is_empty(), "{:?}", p.diagnostics);
        let paths: Vec<String> = node(&p, "r").args.iter().map(|a| a.path.join(".")).collect();
        assert_eq!(paths, vec!["delta.yaw", "delta.pitch", "delta.sub.a", "delta.sub.b", "k.m"]);
    }

    #[test]
    fn struct_args_collide_by_expanded_path() {
        // 展開後に同じパスになれば E003
        let p = parse("r[Rot d=(yaw=2) d.yaw=3]\n");
        assert_eq!(codes(&p), vec!["E003"]);
        // 親と子の衝突（d=2 と d=(y=1)）はパーサーでは見ない。ホストの仕事
        let q = parse("r[Rot d=2 d=(y=1)]\n");
        assert!(q.diagnostics.is_empty(), "{:?}", q.diagnostics);
    }

    #[test]
    fn struct_args_errors() {
        for bad in ["r[Rot d=()]", "r[Rot d=(a=1]", "r[Rot d=(a=1b=2)]", "r[Rot d=(a=1)x=2]"] {
            assert_eq!(codes(&parse(bad)), vec!["E001"], "input: {bad:?}");
        }
        // 複数行にまたがってもよい
        let p = parse("r[Rot d=(\n  yaw=2 # y\n  pitch=1\n)]\n");
        assert!(p.diagnostics.is_empty(), "{:?}", p.diagnostics);
        assert_eq!(node(&p, "r").args.len(), 2);
    }

    #[test]
    fn anonymous_node_inline() {
        let p = parse("Add[a=1 b=2] ==> Show\n");
        assert!(p.diagnostics.is_empty(), "{:?}", p.diagnostics);
        let add = node(&p, "Add@1:1");
        assert!(add.declared);
        assert_eq!(add.ty.as_deref(), Some("Add"));
        assert_eq!(add.args.len(), 2);
        assert_eq!(edge_list(&p), vec!["Add@1:1. ==> Show."]);
    }

    #[test]
    fn anonymous_nodes_are_distinct_and_chain() {
        let p = parse("Add[a=1] ==> Mul[b=3] ==> Show\nAdd[a=1] ==> Out\n");
        assert!(p.diagnostics.is_empty(), "{:?}", p.diagnostics);
        let names: Vec<&str> = p.nodes.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names, vec!["Add@1:1", "Mul@1:14", "Show", "Add@2:1", "Out"]);
        assert_eq!(
            edge_list(&p),
            vec!["Add@1:1. ==> Mul@1:14.", "Mul@1:14. ==> Show.", "Add@2:1. ==> Out."]
        );
    }

    #[test]
    fn anonymous_node_on_the_target_side_with_pin() {
        let p = parse("x ==> Add[b=2].a\n42 ==> Mul[b=2].a\n");
        assert!(p.diagnostics.is_empty(), "{:?}", p.diagnostics);
        assert_eq!(edge_list(&p), vec!["x. ==> Add@1:7.a"]);
        let mul = node(&p, "Mul@2:8");
        assert_eq!(mul.args.len(), 2);
    }

    #[test]
    fn anonymous_node_errors() {
        for bad in [
            "Add[a=1 b=2]",         // 辺につながらない
            "Add[a=1 a=2] ==> x",   // これは E003（下で確認）
            "x ==> Add[a=1",        // ] がない
            "x ==> Add[a=1b=2]",    // 値のあとに空白がない
        ] {
            let p = parse(bad);
            assert!(p.has_errors(), "input: {bad:?}");
        }
        assert_eq!(codes(&parse("Add[a=1 a=2] ==> x\n")), vec!["E003"]);
        // 名前付き宣言は今まで通り
        assert!(parse("foo[Variable x=1] ; foo ==> y\n").diagnostics.is_empty());
    }

    // ---- 仕様どおりでなかった点（PR #1 のレビュー）

    #[test]
    fn string_cannot_span_lines() {
        // 字句規則: 文字列は行をまたげない
        let p = parse("n[T s=\"abc\n]\" ]\n");
        assert_eq!(codes(&p), vec!["E001"]);
        assert_eq!(p.diagnostics[0].span.line, 1);
        assert!(p.nodes.iter().all(|n| n.name != "n"));
        // 改行のエスケープは今まで通り使える
        let p = parse("n[T s=\"a\\nb\"]\n");
        assert!(p.diagnostics.is_empty());
        assert_eq!(node(&p, "n").args[0].value, Value::String("a\nb".into()));
        // リテラル辺でも同じ
        assert_eq!(codes(&parse("\"abc\n\" ==> x\n")), vec!["E001", "E001"]);
    }

    #[test]
    fn comment_right_after_value_is_a_separator() {
        // arg どうしは sep で区切り、sep はコメントを含む
        let p = parse("n[T a=1#c\n b=2]\n");
        assert!(p.diagnostics.is_empty(), "{:?}", p.diagnostics);
        assert_eq!(node(&p, "n").args.len(), 2);
        let p = parse("n[T a=(b=1#c\n c=2)]\n");
        assert!(p.diagnostics.is_empty(), "{:?}", p.diagnostics);
        assert_eq!(node(&p, "n").args.len(), 2);
        let p = parse("x ==> Add[b=1#c\n].a\n");
        assert!(p.diagnostics.is_empty(), "{:?}", p.diagnostics);
        // 文字列の中の # はコメントではない
        let p = parse("n[T s=\"a#b\"]\n");
        assert_eq!(node(&p, "n").args[0].value, Value::String("a#b".into()));
    }

    #[test]
    fn line_starting_with_number_is_not_a_continuation() {
        // 続きの行は、空行、コメント、']'、')'、'パス=' で始まる行、型名だけの行に限る
        // 1 行目は閉じ忘れとして E001、2 行目は普通の行として読み直して E001
        let p = parse("n[T a=1\n123\n");
        assert_eq!(codes(&p), vec!["E001", "E001"]);
        let lines: Vec<usize> = p.diagnostics.iter().map(|d| d.span.line).collect();
        assert_eq!(lines, vec![1, 2]);
    }

    #[test]
    fn failed_statement_leaves_no_anonymous_node() {
        // エラーがあった行は、そこまでの文を残して、残りを読まない
        let p = parse("Add[b=1] ==> \n");
        assert_eq!(codes(&p), vec!["E001"]);
        assert!(p.nodes.is_empty(), "{:?}", p.nodes);
        // エラーより前の文の無名ノードは残る
        let p = parse("Add[b=1] ==> x ; Mul[c=2] ==> \n");
        assert_eq!(codes(&p), vec!["E001"]);
        assert!(p.nodes.iter().any(|n| n.name == "Add@1:1"));
        assert!(p.nodes.iter().all(|n| !n.name.starts_with("Mul@")));
    }

    #[test]
    fn e003_message_names_default_pin() {
        let p = parse("1 ==> foo\n2 ==> foo\n");
        assert_eq!(codes(&p), vec!["E003"]);
        assert!(!p.diagnostics[0].message.contains("''"), "{}", p.diagnostics[0].message);
    }
    #[test]
    fn columns_count_code_points_not_bytes() {
        // あ は UTF-8 で3バイトだが1桁。Mul は 16 桁目（バイトなら 18）
        let p = parse("Add[s=\"あ\"] ==> Mul[b=2] ==> Show\n");
        assert!(p.diagnostics.is_empty(), "{:?}", p.diagnostics);
        let names: Vec<&str> = p.nodes.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names, vec!["Add@1:1", "Mul@1:16", "Show"]);
        let add = node(&p, "Add@1:1");
        assert_eq!((add.span.col, add.span.end_col), (1, 11));
        // 4バイトの絵文字も1桁
        let p = parse("x[T s=\"😀\"] ; y --> z\n");
        assert!(p.diagnostics.is_empty(), "{:?}", p.diagnostics);
        assert_eq!((p.edges[0].span.col, p.edges[0].span.end_col), (14, 21));
    }

    #[test]
    fn diagnostic_columns_count_code_points_after_strings() {
        let p = parse("x[T s=\"日本\" ノード=1]\n");
        assert_eq!(codes(&p), vec!["E001"]);
        let d = &p.diagnostics[0].span;
        assert_eq!((d.line, d.col, d.end_col), (1, 12, 13));
    }

    #[test]
    fn columns_in_multiline_declarations_count_code_points() {
        let p = parse("x ==> Add[\n  s=\"あい\" t=1\n] ==> Show\n");
        assert!(p.diagnostics.is_empty(), "{:?}", p.diagnostics);
        let add = node(&p, "Add@1:7");
        let t = add.args.iter().find(|a| a.path == ["t"]).unwrap();
        assert_eq!((t.span.line, t.span.col), (2, 10));
    }
}
