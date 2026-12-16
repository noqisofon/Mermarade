//! mermarade の CLI。
//!
//!   mermarade [FILE]                         AST を JSON で出す（FILE 省略時は標準入力）
//!   mermarade check FILE                     デモホストの辞書で検証する
//!   mermarade run FILE [-o OUT]              検証して、操作できるアニメーションの HTML を出す
//!
//! 診断は標準エラーに `FILE:行:列: error|warning コード: メッセージ` の形で出す。
//! エラーが1件でもあれば終了コード 1、読み込みや引数の誤りは 2。

use std::io::Read;
use std::process::ExitCode;

use mermarade::{host, parse, to_json, viewer, Diagnostic, Program, Severity};

fn report(name: &str, diags: &[Diagnostic]) {
    for d in diags {
        let sev = match d.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
        };
        eprintln!("{}:{}:{}: {} {}: {}", name, d.span.line, d.span.col, sev, d.code, d.message);
    }
}

fn read_source(path: Option<&str>) -> Result<(String, String), ExitCode> {
    match path {
        Some(p) => std::fs::read_to_string(p).map(|s| (p.to_string(), s)).map_err(|e| {
            eprintln!("{p}: 読めない: {e}");
            ExitCode::from(2)
        }),
        None => {
            let mut s = String::new();
            std::io::stdin().read_to_string(&mut s).map_err(|e| {
                eprintln!("<stdin>: 読めない: {e}");
                ExitCode::from(2)
            })?;
            Ok(("<stdin>".to_string(), s))
        }
    }
}

fn parse_checked(name: &str, src: &str) -> Result<(Program, host::Graph), ExitCode> {
    let program = parse(src);
    report(name, &program.diagnostics);
    match host::check(&program) {
        Ok(g) => Ok((program, g)),
        Err(diags) => {
            if !program.has_errors() {
                report(name, &diags);
            }
            Err(ExitCode::from(1))
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("check") => {
            let (name, src) = match read_source(args.get(1).map(String::as_str)) {
                Ok(v) => v,
                Err(c) => return c,
            };
            match parse_checked(&name, &src) {
                Ok(_) => {
                    eprintln!("{name}: OK");
                    ExitCode::SUCCESS
                }
                Err(c) => c,
            }
        }
        Some("run") => {
            let mut file: Option<&str> = None;
            let mut out: Option<&str> = None;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "-o" => {
                        i += 1;
                        out = args.get(i).map(String::as_str);
                        if out.is_none() {
                            eprintln!("-o には出力ファイル名が必要");
                            return ExitCode::from(2);
                        }
                    }
                    other => file = Some(other),
                }
                i += 1;
            }
            let (name, src) = match read_source(file) {
                Ok(v) => v,
                Err(c) => return c,
            };
            let (_, graph) = match parse_checked(&name, &src) {
                Ok(v) => v,
                Err(c) => return c,
            };
            // 実行時のエラー（循環など）は、ブラウザの画面に出る
            let html = viewer::render_html(&name, &src, &graph);
            match out {
                Some(path) => {
                    if let Err(e) = std::fs::write(path, html) {
                        eprintln!("{path}: 書けない: {e}");
                        return ExitCode::from(2);
                    }
                    eprintln!("{path}: 書き出した");
                }
                None => println!("{html}"),
            }
            ExitCode::SUCCESS
        }
        first => {
            let (name, src) = match read_source(first) {
                Ok(v) => v,
                Err(c) => return c,
            };
            let program = parse(&src);
            println!("{}", to_json(&program));
            report(&name, &program.diagnostics);
            if program.has_errors() {
                ExitCode::from(1)
            } else {
                ExitCode::SUCCESS
            }
        }
    }
}
