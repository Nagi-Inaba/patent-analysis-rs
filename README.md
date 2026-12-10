# patent-analysis-rs

ローカル特許データ（CSV / JSON）を対象に、決定論的なデータ検査・29種類の定量分析・28種類のSVGグラフ描画・ローカルstdio MCPサーバーを提供する Windows x64 向け Rust ツール群です。

Python ランタイムなしで単独実行できます（SVG描画および描画ランタイム診断には Node.js `24.22.1` を使用します）。

## 提供バイナリ

- `patent-analysis`: データ検査、Spec・データセット事前検証、29種類の分析、CSV/テキスト表出力、28マークのSVG描画を行う CLI
- `patent-analysis-mcp`: 許可ルート境界付きで 6 ツールを提供するローカル stdio MCP サーバー

## Python版からの高速化・省メモリ効果

同一データ・同一出力（バイト一致）の条件で、従来の Python 版と比較した代表的な実測目安です（Windows x64・中央値）。

| 作業内容 | 処理時間（Python版 → Rust版） | ピークメモリ（Python版 → Rust版） |
| --- | --- | --- |
| 大規模CSVの構成比集計（300 MiB） | **約 1/33**（9.76秒 → 0.29秒） | **約 1/7.4**（663 → 90 MiB） |
| 発明者分析の集計（5,000件・移動／引用／ネットワーク／類似度） | **約 1/20〜1/26**（2.92〜3.72秒 → 0.11〜0.19秒） | **約 1/2.2〜1/2.6**（52〜54 → 20〜24 MiB） |
| 共起・共同出願ネットワークの集計 | **約 1/21**（5.4秒 → 0.26秒） | **約 1/1.6〜1.7**（152 → 92 MiB） |
| マトリクス・年次推移・集中度などの集計 | **約 1/10〜1/12**（4.8〜11.9秒 → 0.49〜1.07秒） | 最大 **約 1/1.8** 削減 |
| AIツール連携（MCPサーバー起動〜検査〜集計〜描画） | **約 1/4.3**（1.56秒 → 0.36秒、起動〜初期化は **約 1/86**） | **約 1/2.0**（368 → 184 MiB） |
| グラフ描画（SVG生成・Node.js連携込み） | **約 1/1.8〜1/2.2**（0.53〜0.63秒 → 0.24〜0.31秒） | 類似度グラフは **約 1/2.2**（330 → 150 MiB） |

※環境やデータ構成により実測値は変動します。単独のグラフ描画の一部や特定の集計では、高速化とのトレードオフによりピークメモリが Python 版より増える場合があります。

## ビルド

```powershell
cargo build --release --locked
```

生成先:

- `target\release\patent-analysis.exe`
- `target\release\patent-analysis-mcp.exe`

## CLI クイックスタート

入力データと補助証拠（Sidecar）は固定ローカルドライブ上の許可ルート配下に配置し、環境変数 `PATENT_ANALYSIS_ALLOWED_ROOT` にそのルートディレクトリを設定します。ファイルパスは許可ルートからの相対パス（または許可ルート配下のパス）で指定します。

```powershell
$env:PATENT_ANALYSIS_ALLOWED_ROOT = '<input-root-dir>'

# 利用可能な分析・描画マーク・スキーマを確認
patent-analysis capabilities --json
patent-analysis schema analysis-spec-v2.schema.json

# データセットの検査（列名・件数・文字コード・列ロール候補）
patent-analysis inspect input.csv --profile column-alias.v2 --json
patent-analysis inspect input.json --json

# Spec とデータセットの事前検証（標準入力は '-'）
patent-analysis validate-spec spec.json --dataset input.csv

# 分析の実行（JSON / CSV表 / テキスト表）
patent-analysis analyze input.csv --spec spec.json --json
patent-analysis analyze input.csv --spec spec.json --format csv --include-context
```

## 対応する分析（29種）と SVG 描画マーク（28種）

全カタログと各パラメータ・結果スキーマは `patent-analysis capabilities --json` および `patent-analysis schema <name>` で取得できます。

- **基本分析（8種）**: `ranking.v1`, `ranking.v2`, `matrix.v1`, `timeline.v1`, `composition.v1`, `growth.v1`, `concentration.v1`, `lifecycle.v1`
- **応用分析（11種）**: `growth-quadrant.v1`, `entry-exit.v1`, `citation.v1`, `matrix-composition.v1`, `new-entrants.v1`, `compara.v1`, `cooccurrence.v1`, `collaboration-network.v1`, `uniqueness.v1`, `shared-involvement.v1`, `inventor-tracking.v1`
- **発明者分析（10種）**: `inventor-network.v1`, `inventor-ego-network.v1`, `inventor-technology.v1`, `inventor-activity.v1`, `inventor-cluster-flow.v1`, `inventor-similarity.v1`, `inventor-impact.v1`, `inventor-mobility.v1`, `inventor-mobility-flow.v1`, `inventor-mobility-evidence.v1`

発明者分析では、Spec に観測IDおよび発明者IDまたは発明者名の列を明示します。CSV では発明者ID配列をセル内のJSON文字列配列として、JSON v2 では `id_array_format: "native"` で生のJSON配列として指定できます。補助証拠は許可ルートからの相対パスで、JSON Sidecar バンドルまたは9つのCSVテーブルとして渡せます。

## SVG 描画

事前に出力先ディレクトリを固定ローカルドライブ上へ作成し、Node.js `24.22.1` を用意します（`PATH` 上の `node` を自動検出、`--node <path>` で明示指定も可能）。

```powershell
# ランタイム診断
patent-analysis capabilities --check-runtime --json

# 分析結果を標準入力から渡して SVG を生成
$analysis = patent-analysis analyze input.csv --spec spec.json --json
if ($LASTEXITCODE -ne 0) { throw "Analysis failed (exit $LASTEXITCODE)" }
$analysis | patent-analysis render --analysis - --output '<svg-output-dir>' --mark composition-pie-svg.v1 --json
```

主なオプション:

- `--palette standard|colorblind|monochrome|high-contrast`: 配色切替
- `--overlay <overlay.json>`: ランキング図へのラベル重畳
- `--value-labels shown`: 行列バブル図への値ラベル表示

同一内容の SVG 再生成時は `reused` を返します。同名ファイルに異なる内容が既に存在する場合は終了コード `6` で拒否します。

## ローカル stdio MCP サーバー

互いに包含関係を持たない作成済みの入力・出力ディレクトリを `--input-root` / `--output-root` に指定して起動します。

```powershell
patent-analysis-mcp --input-root 'data=<input-root-dir>' --output-root 'svg=<svg-output-dir>'
```

- 機能カタログ取得、スキーマ取得、データセット検査、Spec事前検証、分析実行、SVG描画の 6 ツールを提供します。
- 描画可能な分析結果はセッションあたり最大 4 件のハンドルを厳格 FIFO で保持します（5 件目発行時に最古のハンドルが失効）。`inventor-mobility-evidence.v1` は描画非対象のためスロットを消費しません。
- 不正な起動引数は入力値を露出せず、終了コード `2` と固定の診断文を返します。

## セキュリティ境界と終了コード

入力・出力パスは固定ローカルドライブ上の許可ルート内に制限され、ルート外参照・シンボリックリンク・NTFS ジャンクション・`SUBST` ドライブを拒否します。

- `0`: 正常終了
- `2`: 引数構文エラー、Spec/スキーマ違反、事前検証エラー
- `3`: データ読込・分析・描画の実行エラー
- `4`: 許可ルート外アクセス、シンボリックリンク／ジャンクション／`SUBST` 拒否
- `5`: Node.js ランタイム不在または非対応バージョン
- `6`: 出力先 SVG ファイルの衝突（内容不一致）

## テスト

```powershell
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

Unicode 16.0.0 の文字分類テーブルを再生成する場合は `scripts/generate_unicode.py` を使用します。

## ライセンス

Apache License 2.0（[LICENSE](LICENSE)）。同梱レンダラーバンドルに含まれるサードパーティコンポーネントのライセンス表記は [resources/renderer/THIRD_PARTY_NOTICES.txt](resources/renderer/THIRD_PARTY_NOTICES.txt) を参照してください。
