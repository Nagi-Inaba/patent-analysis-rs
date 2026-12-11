---
name: patent-analysis-cli
description: Windows上のCSV／JSON特許データを検査し、Specに従って集計、比較、レポート照合、SVG描画を行う。
---

# 特許データの検査・分析

入力元、使う列、対象年、分析単位を確認する。ファイルを扱う前に、固定ローカルドライブ上の作業領域を `PATENT_ANALYSIS_ALLOWED_ROOT` に設定する。MCPを使う場合は別々の入出力ルートを起動時に指定する。

1. `inspect` で行数、列名、列ロール候補を確認する。候補が複数ある場合は、Specに使う列を明示する。
2. `capabilities` で36種類の分析と対応する描画マークを確認する。分析ごとのパラメータと結果のスキーマは `schema` で取得する。
3. `validate-spec --dataset` でデータとの整合を確かめてから `analyze` を実行する。複数の分割ファイルは `merge`、時点間の増減は `diff` を使う。
4. 数値や引用を含むレポートは `verify-report` で照合する。再現に必要な入出力のハッシュ、列の対応、分析条件は `--manifest` で保存する。
5. 描画が必要なら `doctor` で環境を確認し、`render` でローカルにSVGを書き出す。

```powershell
patent-analysis inspect input.csv --profile column-alias.v2 --json
patent-analysis validate-spec spec.json --dataset input.csv
patent-analysis analyze input.csv --spec spec.json --manifest lineage.json --json
```

実行例と対応する分析IDは [コマンドと分析カタログ](references/commands.md) にまとめている。
