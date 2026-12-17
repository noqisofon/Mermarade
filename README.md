# Mermarade

ビジュアルプログラミングのコードを Mermaid.js の Flowchart っぽく書けたらいけるんじゃないかな的なやつ。

Blueprint 風のノードプログラムを、Mermaid のようなテキストで書く記法と、その Rust 製パーサーです。
`-->` が実行の流れ、`==>` がデータの流れです。パーサーはノードの意味を知らず、意味はホストが決めます。

```
Tick --> rot
rot[AddRotation target=player deg=2]
player[Square x=0 y=0 w=40 h=40 color=teal]
Add[a=1 b=2] ==> rot.deg
```

## 使い方

```
cargo run -- check examples/breakout.marm              # デモホストで検証
cargo run -- run examples/breakout.marm -o out.html    # 動かせる HTML を出力
cargo run -- examples/spin.marm                        # AST を JSON で出力
cargo test
```

- `src/lib.rs`: パーサーと AST（依存なし）
- `src/host.rs`: 四角や円を動かすデモ用ホスト
- `src/viewer.rs`: HTML ビューア（Rust 実装と同じ挙動の JS ランタイム入り）
- `examples/`: `.marm` のサンプル（`breakout.marm` はブロック崩し）

文法（EBNF と AST）の草案は [docs/spec.md](docs/spec.md) にあります。

## ライセンス

Apache License 2.0
