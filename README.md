# patent-analysis-rs

ローカル特許データ（CSV / JSON）を対象に、決定論的なデータ検査・結合・36種類の定量分析・28種類のSVGグラフ描画・ローカルstdio MCPサーバーを提供する Windows x64 向け Rust ツール群です。

Python ランタイムなしで単独実行できます（SVG描画および描画ランタイム診断には Node.js `24.22.1` を使用します）。

## 提供バイナリ

- `patent-analysis` はデータの検査・結合・分析・照合、SVG描画、環境診断、スキルの配布に使えます。`mcp` サブコマンドでローカルMCPサーバーも起動できます。
- `patent-analysis-mcp` は同じ6ツールを提供するMCP専用バイナリです。既存の起動設定を引き続き使えます。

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

## 環境を診断する

```powershell
patent-analysis doctor --root '<input-root-dir>' --json
```

バイナリのバージョン、OSとアーキテクチャ、登録済みの分析・描画マーク数、内蔵描画バンドルのハッシュを確認できます。`doctor` は Windows の信頼ストアで Node.js の Authenticode 署名と発行元を検証してから、バージョンが `24.22.1` か確認します。`--node <path>` で診断対象を指定できます。

`--root` を省略すると `PATENT_ANALYSIS_ALLOWED_ROOT` を使います。どちらもなければルート検証は省略します。ルートが不正な場合はNode.jsを起動せず、終了コード4を返します。JSONには検査結果を記録し、マシン固有のパスは含めません。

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

## データ結合

```powershell
patent-analysis merge part-1.csv part-2.json --output merged.csv --dedupe-key PublicationNumber --json
```

最初のヘッダーに後続の新規列を出現順で追加します。足りないセルは空欄にし、UTF-8のCSVを出力します。出力先のディレクトリは許可ルート配下に作成しておきます。入力全体は最大300 MiB、10万行、200万セルです。

重複キーを指定すると、空欄以外の値が完全一致する行のうち最初の行を残します。`--dedupe-policy last` では最後の行を元の出現順で残します。列が存在しない入力や空欄のキーは重複判定から外れます。既存ファイルがある場合は終了コード6を返し、`--overwrite` 指定時のみ置換します。`--json` のレシートには入力ごとのルート相対パス、行数、SHA-256、重複除外件数と出力行数・SHA-256が含まれます。

## 実行来歴の保存

`inspect`、`analyze`、`merge`、`render` に `--manifest <file.json>` を付けると、入力と処理条件を別のJSONに保存できます。保存先は許可ルート配下に置きます。標準出力の形式はそのまま使えます。

```powershell
patent-analysis analyze input.csv --spec spec.json --json --manifest analysis-record.json
patent-analysis merge part-1.csv part-2.json --output merged.csv --manifest merge-record.json --json
```

- `public_lineage` には入力のルート相対パス、SHA-256、行数、出力のSHA-256を保存します。標準入力のパスは `null` です。分析では適用された列バインディング、母集団の件数、対象年と公開遅延の警告を記録します。
- `analytical_assumptions` にはファミリーの数え方、正規化プロファイル、重複判定、公開遅延の基準日や描画の設定を記録します。
- `reproducibility_params` にはバイナリと契約のバージョン、検証済みSpec、実行オプションを記録します。Specに絶対パスを含む値があれば伏せ、`spec_redacted` を付けます。

出力のハッシュは `inspect` と `analyze` では標準出力、`merge` と `render` では作成したCSVやSVGのバイト列を対象にします。来歴ファイルには時刻を入れず、同じ入力と条件から同じ正規JSONを生成します。処理が失敗した場合は来歴を公開しません。保存先にファイルがある場合は終了コード6を返します。

## レポートの数値・引用を照合する

`verify-report` は、Markdownに記載した参照先と表示値を分析結果JSONで照合します。複数の結果ファイルをまとめて渡せます。

```powershell
patent-analysis verify-report report.md --analyses ranking.json composition.json --strict --json
patent-analysis verify-report report.md --analyses ranking.json --strict --dataset input.csv --key-column Id --json
```

- `{{composition.v1:/data/items/0/share}}` または `{{composition.v1.data.items.0.share}}` で、分析結果の項目を参照します。
- `{{composition.v1:/data/items/0/share=0.25}}` や `25% <!-- ref: composition.v1:/data/items/0/share -->` で表示値も照合します。値は表示桁に丸めた範囲で比較します。`%` が付いた表示は、割合の結果を100倍して比較します。末尾が `_percent` の項目と `percent` は百分率の値として扱います。
- `--strict` では本文・表にある参照のない数値を行番号付きで報告します。日付や公報番号などは検査の対象外です。参照先が不要な数値は、同じ行に `<!-- allow-number: 10 -->` のように明示できます。
- `> [A001:Title] 「熱交換器」` のような引用は、`--strict` とデータセット指定を組み合わせて照合します。キー `A001` の一意な行にある列 `Title` に引用文字列が含まれることを確認します。

検証が通ると終了コード0を返します。JSON破損、分析IDの重複、引用照合に必要な引数の不足は2です。ファイルへのアクセス拒否と照合不一致は3、コマンド構文の誤りは4です。

## スナップショットの差分を確認する

`diff` は、基準と現在のCSVまたはJSONをキー列で突き合わせます。各ファイルで同じキーが複数回出る場合は先頭の行を使い、空欄と重複の件数を要約に残します。

```powershell
patent-analysis diff baseline.csv current.json --key Id --applicant-col Applicant --class-col IPC --status-col Status --format markdown
```

既定の出力はJSONです。出願人と分類の列を指定すると、複数値をセミコロンまたは縦線で区切って件数を集計します。増減上位は `--top-n` で件数を指定できます。基準件数が0の増減率は `null` です。ステータスは継続するキーだけを比較します。追加・削除のキー一覧は別々に最大1,000件で、要約には全件数を表示します。

## 対応する分析（36種）と SVG 描画マーク（28種）

全カタログと各パラメータ・結果スキーマは `patent-analysis capabilities --json` および `patent-analysis schema <name>` で取得できます。

- **基本分析（8種）**: `ranking.v1`, `ranking.v2`, `matrix.v1`, `timeline.v1`, `composition.v1`, `growth.v1`, `concentration.v1`, `lifecycle.v1`
- **応用分析（11種）**: `growth-quadrant.v1`, `entry-exit.v1`, `citation.v1`, `matrix-composition.v1`, `new-entrants.v1`, `compara.v1`, `cooccurrence.v1`, `collaboration-network.v1`, `uniqueness.v1`, `shared-involvement.v1`, `inventor-tracking.v1`
- **発明者分析（10種）**: `inventor-network.v1`, `inventor-ego-network.v1`, `inventor-technology.v1`, `inventor-activity.v1`, `inventor-cluster-flow.v1`, `inventor-similarity.v1`, `inventor-impact.v1`, `inventor-mobility.v1`, `inventor-mobility-flow.v1`, `inventor-mobility-evidence.v1`

発明者分析では、Spec に観測IDおよび発明者IDまたは発明者名の列を明示します。CSV では発明者ID配列をセル内のJSON文字列配列として、JSON v2 では `id_array_format: "native"` で生のJSON配列として指定できます。補助証拠は許可ルートからの相対パスで、JSON Sidecar バンドルまたは9つのCSVテーブルとして渡せます。

### ポートフォリオ分析

- `rta.v1` は `applicant_role` と `classification_role` で出願人と技術分類を指定します。複数値の組はそれぞれ1件と数えます。分母が0のセルのRTAは `null` です。RTAが1を超える組を特化上位として返します。上位件数は `top_n` で指定できます。
- `portfolio-diversity.v1` は `category_role` の構成に対するHHI、シャノンエントロピー（自然対数）、均等度、ジニ係数、CR4を計算します。`group_role` があればグループ別も返します。`date_role`、`start_year`、`end_year` の3項目を指定すると、両端年の対象行数からCAGRを計算します。開始年の件数が0か、開始年と終了年が同じ場合は `null` です。
- `family-footprint.v1` は `family_role`、`applicant_role`、`country_role` を使い、ファミリー内の行数、出願人×国・地域コードの行数とファミリー数を集計します。複数国比率の分母は有効な2文字の国・地域コードを1件以上持つファミリーです。母集団は `family_mode: "records"` を指定します。

### テキストと空白領域の分析

分析Specの `text_roles` に、タイトルや要約などの1〜4列を指定します。テキストをNFKCで正規化し、英数字、カタカナ、漢字の語に分けます。たとえば `CO2`、`li-ion`、`センサー`、`熱交換器` を保持します。

- `text-keywords.v1` はTF-IDFまたはBM25で特徴語を集計します。`min_df` と `max_df_ratio` で対象語を絞れます。`group_role` でグループ別、または `date_role` で年別に集計するときも、文書頻度の重みは母集団全体から計算します。
- `text-cooccurrence.v1` は同じ文書に現れる語を結びます。Jaccard、Dice、コサイン、PMI、リフトから重みを選べます。コミュニティは正の重みを使い、ラベルを最大30回同期更新して求めます。
- `representative-patents.v1` は、母集団の中心に近く、すでに選んだ文献と似すぎない公報を選びます。空でない文書には一意な `id_role` が必要です。`target_id` を指定すると、その公報と似ている文献も返します。
- `whitespace.v1` は `row_role` と `col_role` の上位区分を掛け合わせ、周辺の出現数が多く、セルの出現数が少ない組を上位に並べます。`applicant_role` を指定すると、母集団の上位出願人の不在も考慮します。対象出願人がいない場合、不在度の加点は0です。

定型語は既定で集計から除外します。`extra_stopwords` で除外語を足し、`keep_words` で残す語を指定できます。`include_kanji_bigrams` を有効にすると、漢字が4字以上続く箇所から、元の語に加えて重なり合う2字の組も数えます。上限は1文書8,192トークン、全体100万トークン、語彙10万語です。トークン数の上限は除外語を取り除く前に適用します。

4分析ともJSONとCSV／テキスト表に出力でき、MCPからも集計できます。

### 正規化と公開遅延

カタログで対応と表示される分析では、Specの `normalization.profiles` に以下のIDを指定できます。未指定のプロファイルは適用されません。

- `applicant.extended.v1` は出願人の接頭・接尾の法人格に公的法人と各国の表記を追加します。
- `name.cjk-compact.v1` は氏名にNFKCを適用し、漢字・かな・ハングルなどの文字同士に挟まれた空白を除去します。
- `date.auto.v1` は4桁年、8桁日付、ハイフン・スラッシュ区切りの日付、1900年方式のシリアル値（20,000〜60,000）を解釈します。年次集計では年を使い、日単位のファミリー代表選択には日まで解釈できる値を使います。

年次推移、成長率、成長象限、ライフサイクル、参入・退出では `analyze --as-of-date YYYY-MM-DD` またはSpecの `as_of_date` を指定できます。指定日から直近18か月と対象期間が重なる年を `warnings` の `publication_lag_window` に記録します。集計値は変わりません。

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

互いに包含関係を持たない作成済みの入力・出力ディレクトリを `--input-root` と `--output-root` に指定して起動します。MCPクライアントの起動設定では、`patent-analysis` を実行ファイルにし、`mcp` を引数の先頭に置きます。

```powershell
patent-analysis mcp --input-root 'data=<input-root-dir>' --output-root 'svg=<svg-output-dir>'
```

`patent-analysis-mcp` を実行ファイルに指定する既存設定も使えます。専用バイナリの引数には `mcp` を含めません。

- 機能カタログ取得、スキーマ取得、データセット検査、Spec事前検証、分析実行、SVG描画の 6 ツールを提供します。
- 描画可能な分析結果はセッションあたり最大 4 件のハンドルを厳格 FIFO で保持します（5 件目発行時に最古のハンドルが失効）。`inventor-mobility-evidence.v1` は描画非対象のためスロットを消費しません。
- 不正な起動引数は入力値を露出せず、終了コード `2` と固定の診断文を返します。

## 内蔵スキルを確認・インストールする

```powershell
patent-analysis skills list --json
patent-analysis skills install --target dir --dest '<skill-dir>' --json
patent-analysis skills install --target codex
```

`list` は `SKILL.md` と `references/commands.md` のファイル名、バイト数、SHA-256を表示します。`install` の `--target dir` では `--dest` が必須です。相対パスは許可ルートから解決します。

`codex`、`claude`、`gemini` を指定すると、既定ではホーム配下の `.codex/skills/patent-analysis-cli`、`.claude/skills/patent-analysis-cli`、`.gemini/skills/patent-analysis-cli` にそれぞれ配置します。`--dest` でインストール先を変更できます。既存ファイルは `--overwrite` を指定した場合に原子的に置換します。JSONレシートに保存先の絶対パスは含まれません。

## セキュリティ境界と終了コード

許可ルートを使うコマンドは、固定ローカルドライブ上のルート内だけを扱います。`render` のSVG出力先とクライアント別の `skills install` の保存先にも固定ローカルドライブの条件が適用されます。各コマンドは対象パスのシンボリックリンク、NTFSジャンクション、`SUBST` ドライブを拒否します。

- **0** 正常終了
- **1** 出力ストリームやMCP通信の失敗
- **2** Spec・操作計画・描画入力などの契約違反。MCPでは起動設定の誤り
- **3** `inspect`、`analyze`、`merge`、`verify-report`、`diff` などのファイルアクセス拒否や読込失敗。`render` の分析結果・オーバーレイ読込失敗、データセット事前検証・レポート照合の不一致も該当
- **4** CLIの構文誤り。必須の `render --json` を省略した場合、`doctor` のルート検証や `skills install` の保存先検証で拒否された場合も該当
- **5** 描画ランタイムが利用できない、またはバージョンなどが不一致。`doctor` のNode.js署名検証の失敗も該当
- **6** SVGの既存内容との衝突、SVG出力先を開けない場合、CSV結合・実行来歴・スキル配布のファイル衝突

## テスト

```powershell
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

Unicode 16.0.0 の文字分類テーブルを再生成する場合は `scripts/generate_unicode.py` を使用します。

## ライセンス

Apache License 2.0（[LICENSE](LICENSE)）。同梱レンダラーバンドルに含まれるサードパーティコンポーネントのライセンス表記は [resources/renderer/THIRD_PARTY_NOTICES.txt](resources/renderer/THIRD_PARTY_NOTICES.txt) を参照してください。
