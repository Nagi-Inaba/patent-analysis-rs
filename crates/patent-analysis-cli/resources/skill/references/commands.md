# コマンドと分析カタログ

ファイル名は例です。`<input-root-dir>`、`<svg-output-dir>`、`<skill-dir>` は実際の作業先に置き換えてください。入力を `-` にすると、そのオプションが対応している場合は標準入力を読みます。

## コマンド

```powershell
patent-analysis --help
patent-analysis doctor --root '<input-root-dir>' --json
patent-analysis contract --json
patent-analysis capabilities --json
patent-analysis capabilities --check-runtime --json
patent-analysis schema analysis-spec-v2.schema.json
patent-analysis validate-plan plan.json --json
patent-analysis inspect input.csv --profile column-alias.v2 --json
patent-analysis validate-spec spec.json --dataset input.csv
patent-analysis analyze input.csv --spec spec.json --format csv --include-context
patent-analysis merge first.csv second.json --output merged.csv --dedupe-key PublicationNumber --json
patent-analysis diff baseline.csv current.json --key PublicationNumber --format markdown
patent-analysis verify-report report.md --analyses result.json --strict --json
patent-analysis render --analysis result.json --output '<svg-output-dir>' --json
patent-analysis mcp --input-root 'data=<input-root-dir>' --output-root 'svg=<svg-output-dir>'
patent-analysis skills list --json
patent-analysis skills install --target dir --dest '<skill-dir>' --json
```

- `contract` と `validate-plan` は操作計画の契約に対応します。分析設定には `schema` と `validate-spec` を使います。
- `analyze` は `--json` で構造化結果を、`--format csv` または `--format text` で表を出力します。表に集計条件を含めるには `--include-context` を使います。
- `inspect`、`analyze`、`merge`、`render` は `--manifest <out.json>` で来歴を保存します。集計や描画の標準出力は変わりません。
- `render` は作成済みの固定ローカル出力ディレクトリと Node.js `24.22.1` を使います。`capabilities` で各分析に対応する描画マークを確認できます。
- MCPは標準入出力で動きます。入力ルートと出力ルートは互いに包含しないよう指定します。
- `skills install` の `--target` は `codex`、`claude`、`gemini`、`dir` から選びます。`dir` の保存先は許可ルート配下です。既存ファイルを更新するときだけ `--overwrite` を指定します。

## 分析ID（36種）

- 基本（8種） `ranking.v1`、`ranking.v2`、`matrix.v1`、`timeline.v1`、`composition.v1`、`growth.v1`、`concentration.v1`、`lifecycle.v1`
- 応用（11種） `growth-quadrant.v1`、`entry-exit.v1`、`citation.v1`、`matrix-composition.v1`、`new-entrants.v1`、`compara.v1`、`cooccurrence.v1`、`collaboration-network.v1`、`uniqueness.v1`、`shared-involvement.v1`、`inventor-tracking.v1`
- 発明者（10種） `inventor-network.v1`、`inventor-ego-network.v1`、`inventor-technology.v1`、`inventor-activity.v1`、`inventor-cluster-flow.v1`、`inventor-similarity.v1`、`inventor-impact.v1`、`inventor-mobility.v1`、`inventor-mobility-flow.v1`、`inventor-mobility-evidence.v1`
- ポートフォリオ（3種） `rta.v1`、`portfolio-diversity.v1`、`family-footprint.v1`
- テキスト・空白領域（4種） `text-keywords.v1`、`text-cooccurrence.v1`、`representative-patents.v1`、`whitespace.v1`

## 終了コード

- 0は正常終了です。2はSpec・スキーマなど契約上の不正を示します。
- 3は入力ファイルのアクセス拒否・読込失敗や照合不一致を、4はコマンド構文の誤りや `doctor`・`skills install` の保存先／診断対象ルートの拒否を示します。
- 5は描画ランタイムを利用できない場合、6は出力先でファイルが衝突した場合に返ります。
- MCPの起動設定エラーは2、標準入出力の失敗は1です。
