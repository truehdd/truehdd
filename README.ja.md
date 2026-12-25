# truehdd
[![CI](https://github.com/truehdd/truehdd/workflows/CI/badge.svg)](https://github.com/truehdd/truehdd/actions/workflows/ci.yml)
[![Artifacts](https://github.com/truehdd/truehdd/workflows/Artifacts/badge.svg)](https://github.com/truehdd/truehdd/actions/workflows/release.yml)
[![Github all releases](https://img.shields.io/github/downloads/truehdd/truehdd/total.svg)](https://GitHub.com/truehdd/truehdd/releases/)

Dolby TrueHD ビットストリームをデコードするコマンドラインツールである。

**言語:** [English](README.md) | [简体中文](README.zh-CN.md) | 日本語

> ⚠️ **実験的ツール** 
> 
> 本ツールは研究・開発用途を目的としている。  
> 本番環境やエンドユーザーの再生システムでの使用は想定していない。
> 
> 💡 **新しいアイデアがあるか？**  
> 
> 追加すべき有用な機能があれば、issue や discussion を開いて知らせてほしい。

## 概要

`truehdd` は [truehd](truehd/) ライブラリの CLI フロントエンドで、Dolby TrueHD 音声ビットストリームのデコード機能を提供する。
DVD-Audio が用いる Meridian Lossless Packing ストリームも読み取り、`verify` でいずれも適合性ルールと照合できる。

## インストール

### ソースからビルド

Rust 1.95.0 以降が必要である：

```bash
git clone https://github.com/truehdd/truehdd
cd truehdd
cargo build --release
```

コンパイルされたバイナリは `target/release/truehdd` にある。

## 使用方法

```
truehdd [オプション] <コマンド>

コマンド:
  decode    TrueHD ストリームを PCM 音声にデコード
  info      ストリーム情報を表示
  verify    TrueHD ストリームを適合性ルールと照合
  help      このメッセージまたは指定されたサブコマンドのヘルプを表示する

オプション:
      --loglevel <LOGLEVEL>         ログレベルを設定 [デフォルト: info]
                                    [可能な値: off, error, warn, info, debug, trace]
      --strict                      警告を致命的エラーとして扱う（最初の警告で終了）
      --log-format <LOG_FORMAT>     ログ出力形式 [デフォルト: plain]
                                    [可能な値: plain, json]
      --progress                    操作中に進捗バーを表示
  -h, --help                        ヘルプを表示する
  -V, --version                     バージョンを表示する
```

## コマンド

### `info` - ストリーム解析

TrueHD ストリームを解析し、デコードを行わずにその構造と特性に関する詳細な情報を表示する。

**使用法：** `truehdd info [オプション] <入力>`

```
引数:
  <入力>  入力 TrueHD ビットストリーム

オプション:
      --loglevel <LOGLEVEL>      ログレベルを設定 [デフォルト: info]
                                 [可能な値: off, error, warn, info, debug, trace]
      --quick                    先頭の 10 秒だけを読む（長さは測定しない）
      --json                     機械可読な記述を標準出力に出力
      --strict                   警告を致命的エラーとして扱う（最初の警告で失敗）
      --log-format <LOG_FORMAT>  ログ出力形式 [デフォルト: plain] [可能な値: plain, json]
      --progress                 処理中に進捗バーを表示
  -h, --help                     ヘルプを表示
```

**使用例：**
```bash
# TrueHD ファイルを解析
truehdd info movie.thd

# 先頭の 10 秒からストリームを表示
truehdd info --quick movie.thd

# 同じ内容をプログラム向けに出力
truehdd info --quick --json movie.thd
```

`--quick` はストリームの先頭 10 秒（12000 アクセスユニット）で読み取りを止める。ストリームの記述とトリムの検出にはこれで足り、映画 1 本を読み通す必要がない。長さ、サイズ、平均データレートはストリーム全体を必要とするため省略され、それより後で起きる変化は検出されない。

5.1 の導入部に Atmos が続く場合のように、途中でレイアウトが変わるストリームは、レイアウトごとに 1 つのセグメントとして記述され、各セグメントが始まるアクセスユニットと時刻が示される。

**機械可読な出力：**

`--json` を指定すると、レポートの代わりにオブジェクトを標準出力に 1 つ出力する。次の例はオブジェクトプレゼンテーションだけに短縮してある：

```json
{
  "version": "0.7.0",
  "input": "movie.thd",
  "complete": false,
  "frames": 12000,
  "rejectedFrames": 0,
  "bytes": 5767168,
  "duration": null,
  "timestamp": null,
  "trimmedSamples": 51200,
  "segments": [
    {"startFrame": 0, "startTime": 0.0, "frames": 12000, "samples": 480000,
     "formatSync": "FBA", "sampleRate": 48000, "variableRate": true,
     "peakDataRate": 5997, "substreams": 4, "atmos": true,
     "presentations": [
       {"index": 3, "channels": 14, "type": "independent", "of": null,
        "bedConfiguration": ["LFE"], "dialogueLevel": -31, "mixLevel": 105,
        "drcDefault": null, "channelFormat": null, "surroundEx": null,
        "channelDistribution": null}
     ]}
  ]
}
```

`--quick` で実行した場合 `complete` は `false` であり、`duration` は `null`、最後のセグメントは読み取ったフレームだけを数える。`duration` と `startTime` の単位は秒、`peakDataRate` は kbps である。`rejectedFrames` は抽出器が拒否したフレーム候補の数である。`trimmedSamples` は、ストリームがトリムを示さない場合、または読み取った範囲に示されなかった場合に `null` となる。プレゼンテーションの `type` は `copy`、`downmix`、`independent` のいずれかで、元になるプレゼンテーションは `of` に入る。プレゼンテーション 0 から 2 は `channelAssignment` を、オブジェクトプレゼンテーションは `bedConfiguration` を持ち、後者の `channels` はエレメント数である。

### `verify` - 適合性チェック

ストリーム全体を解析し、最初の問題で停止せずに、発火したすべての適合性チェックを報告する。各診断にはルール ID、深刻度、アクセスユニット、byte.bit 位置が付く。続く要約では、ルールごとの集計、ストリームの形式、上限に対する FIFO ピーク、スプライスが残した分岐点、ストリームが適合するディスク形式、そして判定を表示する。

ビットストリームとしては適合していても、どのディスク形式にも収録できない場合がある。これは `CONFORMANT, NOT DISC-AUTHORABLE` として報告され、終了コードは 0 である。ディスクの規則とコーデックの規則は別物だからである。

**使用法：** `truehdd verify [オプション] <入力>`

```
引数:
  <入力>  入力 TrueHD ビットストリーム（標準入力には "-" を使用）

オプション:
      --fail-on <SEVERITY>       終了コード 0 となる最も重い深刻度 [デフォルト: error]
                                 [可能な値: info, warning, error, fatal]
      --max-per-rule <N>         同じルールの診断はこの件数で表示を打ち切る。
                                 0 ならすべて表示 [デフォルト: 20]
      --json                     レポートの代わりに 1 行に 1 つの JSON オブジェクトを出力
      --summary-only             要約のみを表示
      --loglevel <LOGLEVEL>      ログレベルを設定 [デフォルト: info]
                                 [可能な値: off, error, warn, info, debug, trace]
      --strict                   警告を致命的エラーとして扱う（最初の警告で失敗）
      --log-format <LOG_FORMAT>  ログ出力形式 [デフォルト: plain] [可能な値: plain, json]
      --progress                 処理中に進捗バーを表示
  -h, --help                     ヘルプを表示
```

**使用例：**
```bash
# 適合性ルールと照合する
truehdd verify movie.thd

# 警告以上を失敗として扱う
truehdd verify --fail-on warning movie.thd

# 診断ごとに 1 つの JSON オブジェクトを出力する
truehdd verify --json movie.thd
```

### `decode` - 音声デコード

TrueHD ストリームを PCM 音声にデコードする。

**使用法：** `truehdd decode [オプション] <入力>`

```
引数:
  <入力>  入力 TrueHD ビットストリーム（標準入力には "-" を使用）

オプション:
      --output-path <PATH>       音声およびメタデータファイルの出力パス。"-" を指定すると raw PCM を
                                 標準出力に書き出す（--format pcm と、0〜2 のプレゼンテーション
                                 1 つの指定が必要）
      --format <FORMAT>          音声出力形式（プレゼンテーション 3 では常に CAF が使用される）
                                 [デフォルト: caf] [可能な値: caf, pcm, w64]
      --presentation <SELECTION> デコードするプレゼンテーション：インデックス (0-3)、リスト (0,1,3)、
                                 "all"、または利用可能な最上位を示す "max" [デフォルト: max]
      --no-estimate-progress     進捗推定を無効化
      --bed-conform              Atmos コンテンツのベッド適合を有効化
      --metadata-only            オブジェクトオーディオメタデータのみを出力し、PCM 出力を省略
      --fill-gaps                シームレス分岐で欠けた時間（1 回につき最大 75 ms）を無音として書き出す
      --json                     機械可読な結果の要約を標準出力に出力
      --warp-mode <WARP_MODE>    メタデータにない場合のワープモードを指定
                                 [可能な値: normal, warping, prologiciix, loro]
      --frame-rate <RATE>        Atmos マスターに記録するタイムコードのフレームレート
                                 [デフォルト: 24] [可能な値: 23.976, 24, 25, 29.97, 29.97df, 30]
      --probe-range <PROBE_RANGE>
                                 --bed-conform 使用時に Atmos メタデータを探索する
                                 アクセスユニットの上限。メジャーシンクがオブジェクトを
                                 宣言しないストリームにのみ適用 [デフォルト: 12000]
      --evo-key <KEY>            この HMAC-SHA-256 鍵で Evolution フレーム保護を検証
                                 16 進数、または 16 進数を記した @FILE で指定
      --loglevel <LOGLEVEL>      ログレベルを設定 [デフォルト: info]
      --strict                   警告を致命的エラーとして扱う（最初の警告で失敗）
      --log-format <LOG_FORMAT>  ログ出力形式 [デフォルト: plain]
      --progress                 処理中に進捗バーを表示
  -h, --help                     ヘルプを表示
```

**出力ファイル：**

デフォルトでは、利用可能な最大のプレゼンテーションインデックスがデコードに選択される。
`--output-path` を指定すると、ツールは適切な出力ファイルを生成する：

- **チャンネルプレゼンテーション：** プレゼンテーションインデックス 0、1、または 2 の以下のファイルのいずれか
  - `output.caf` - Core Audio Format での PCM データ
  - `output.pcm` - Raw の PCM データ（`--format pcm` を使用した場合）
  - `output.wav` - Wave64 形式（`--format w64` を使用した場合）


- **オブジェクトプレゼンテーション：** プレゼンテーションインデックス 3 の Dolby Atmos マスターファイルセット（存在する場合）
  1. `output.atmos` - プレゼンテーションに関する基本情報
  2. `output.atmos.audio` - Core Audio Format によるすべてのベッド信号とオブジェクトの音声
  3. `output.atmos.metadata` - 静的および動的信号の 3D 位置座標

  **注意：** プレゼンテーション 3 では `--format` オプションに関係なく常に CAF 形式が使用される。`--bed-conform` を使用してベッドチャンネルを 7.1.2 レイアウトに変換する。


- **複数プレゼンテーション：** リストや `all`、複数のプレゼンテーションを選択した場合、実際に存在するプレゼンテーションが 1 つだけであっても、各出力ファイルにプレゼンテーションインデックスの接尾辞が付く（例：`output_p1.caf`、`output_p3.atmos`）。選択したプレゼンテーションは 1 回のデコードで処理され、サブストリームが共有する処理は再利用される。

**標準出力への書き出し：**

`--output-path -` は、デコードしながら音声を標準出力に書き出し、他のプログラムが読み取れるようにする。内容は `.pcm` ファイルと同じ raw PCM であるため `--format pcm` が必要であり、サンプリングレートとチャンネルは読み取る側に別途指定する必要がある。これらは標準エラー出力のログに示される。書き出せるプレゼンテーションは 1 つのみで、`--json` と `--metadata-only` は併用できない。

オブジェクトオーディオはメタデータを伴う必要があるため、標準出力には書き出せない。既定の選択ではストリームに含まれていればこれが選ばれるため、Atmos ストリームではプレゼンテーション 0、1、2 のいずれかを指定する。raw PCM ではレイアウトの変化も表せない。ストリームの途中でサンプリングレート、チャンネル、またはその順序が変わる場合は、それ以前の音声を書き出したうえで終了コード 6 で終了する。読み取る側がパイプを閉じた場合も、メッセージを出さずに同じコードで終了する。

**メタデータのみの出力：**

`--metadata-only` はオブジェクトプレゼンテーションの `.atmos` ヘッダーと `.atmos.metadata` のみを書き出し、音声ファイルを省略する。大量の PCM を生成せずにメタデータを確認・収集する場合に有用である。メタデータの内容は完全なデコードと同一である。`.atmos` ヘッダーには書き出さなかった音声ファイル名が残るため、得られるのはメタデータ一式であり、そのまま読み込めるマスターではない。オブジェクトオーディオメタデータを含まないプレゼンテーションでは何も書き出されない。

**Evolution フレーム保護：**

Evolution フレームは、アクセスユニットとそのフレーム自身に対する切り詰めた HMAC-SHA-256 を保護ワードとして持つ。検証にはエンコーダが用いた鍵が必要だが、鍵は内蔵されていないため、`--evo-key` で 16 進数、または 16 進数を記した `@FILE` として与える。指定しなければ何も検証しない。不一致はデフォルトでは警告となり、要約に集計される。`--strict` の下では最初の不一致でデコードを中止する。Evolution フレームを含まないストリームは、失敗ではなく検証したフレーム数 0 として報告される。

**機械可読な出力：**

`--json` を指定すると、デコード完了時に結果オブジェクトを標準出力に 1 つ出力する。呼び出し側はどのファイルが生成されたかを推測する必要がない：

```json
{
  "version": "0.5.0",
  "input": "movie.thd",
  "frames": 225526,
  "skippedFrames": 0,
  "concealedFrames": 0,
  "branches": 0,
  "invalidBranches": 0,
  "evoChecked": 0,
  "evoFailed": 0,
  "samples": 9021040,
  "filledSamples": 0,
  "sampleRate": 48000,
  "presentations": [
    {"index": 3, "format": "damf", "channels": 12,
     "files": ["out.atmos", "out.atmos.audio", "out.atmos.metadata"],
     "segments": [
       {"startFrame": 0, "startTime": 0, "frames": 225526, "samples": 9021040,
        "sampleRate": 48000, "format": "damf", "channels": 12,
        "bedChannels": 1, "objects": 11,
        "files": ["out.atmos", "out.atmos.audio", "out.atmos.metadata"]}
     ]}
  ]
}
```

途中でレイアウトが変わるストリームはセグメントごとに別のファイル群として書き出され、`segments` がそれらを列挙する。各項目は、そのセグメントがストリーム中で始まるアクセスユニットと時刻（秒）、長さ、およびそのセグメントのファイルを示す。オブジェクトオーディオメタデータを持たないセグメントでは `bedChannels` と `objects` は `null` である。5.1 が Atmos に変わる場合のように、あるセグメントが直前のセグメントとは別のプレゼンテーションに属することがあるため、全体のタイムラインが必要な呼び出し側はすべてのプレゼンテーションのセグメントを読む。

`channels` はチャンネル数が判明するまで `null` である。`skippedFrames` は抽出器が利用できず再同期によって飛ばしたフレーム数である。`concealedFrames` は解析またはデコードできず、代わりに無音として書き出したフレーム数であり、`frames` にも含まれる。`branches` はデコーダのバッファモデルを満たすシームレス分岐点の数、`invalidBranches` は満たさないものの数であり、後者は適合性の問題であってデコード結果のサンプルは変わらない。`filledSamples` は `samples` のうち `--fill-gaps` が無音として書き出した分であり、プレゼンテーション数に関係なくストリームとして 1 回だけ数え、オプションなしでは 0 である。`version` はプログラムのバージョンであり、フィールドが増えても変わらない。ログは標準エラーに出力されるため、標準出力にはこのオブジェクトのみが含まれる。ログも機械可読にする場合は `--log-format json` を使用する。

`--log-format json` と併用した `--progress` は、進捗バーの代わりに、端末かどうかやログレベルに関係なく、毎秒 2 回ほどログにレコードを書き出す：

```json
{"ts":"2026-11-30T05:12:01Z","lvl":"INFO","msg":"Decoded 26240 frames (00:00:21.867)","event":"progress","frames":26240,"samples":1049600,"sampleRate":48000,"time":21.867,"totalFrames":605459}
```

`time` はそれまでにデコードしたストリームの秒数、`samples` はそのサンプル数であり、`--fill-gaps` の無音も含む。`sampleRate` は直近のアクセスユニットのサンプリングレートであるため、レートが途中で変わる場合は `time` を用いるのがよい。`totalFrames` は、フレームを事前に数えていない場合、すなわちパイプ入力または `--no-estimate-progress` の指定時に `null` となる。

plain 形式のログでは、進捗バーは端末にのみ描画される。ログの出力先がパイプまたはファイルの場合、`--progress` は同じメッセージ `Decoded 26240 frames (00:00:21.867)` を同じ間隔でログ行として書き出す。これもログレベルに左右されない。

終了コードはどの段階で失敗したかを示す：

| コード | 意味 |
| --- | --- |
| 0 | 成功 |
| 1 | 分類されていない失敗 |
| 2 | コマンドラインが不正 |
| 3 | 入力を読み取れない |
| 4 | ビットストリームを解析できない |
| 5 | 音声をデコードできない |
| 6 | 出力を書き出せない |
| 7 | ストリームが適合していない（`verify` のみ） |

`--strict` を使用した場合、スキップされたフレームも失敗として扱う。

**破損したストリーム：**

解析またはデコードに失敗したフレームは報告され、次のメジャーシンクからデコードを再開する。中止はしない。デコード開始後にこうして失われたフレームは無音として書き出されるため、以降の音声は同期を保つ。最初の問題で失敗させる場合は `--strict` を使用する。

**欠けた時間：**

シームレス分岐でアクセスユニットを落としたリマックスでは、次のメジャーシンクの時刻が直前のアクセスユニットの終わりより少し先になることがあり、そのまま再生するプレイヤーはそれ以降、早くなる。破損したストリームで抽出器が飛ばしたフレームも、同じギャップを残す。`--fill-gaps` は欠けた時間を、そのアクセスユニットの前に、そのレイアウトで、選択した全プレゼンテーションに無音として書き出す。オブジェクトオーディオメタデータと、要約および進捗レコードの時間もそれに合わせて後ろへずれる。補うのは 1 回の接合につき最大 75 ms で、それより長い飛びは別のタイムラインとみなしてそのままにし、直前のアクセスユニットを繰り返すアクセスユニットもそのままにする。ストリームの時刻は 65,536 サンプルごとに一巡するため、無関係な 2 本のストリームの接合が偶然このようなギャップと読まれ、同じく補われることがある。そのため、このオプションは既定で無効である。

この無音はストリームの時間であってアクセスユニットではないため、`frames`、セグメント名、`--probe-range` はオプションなしの場合と同じに数える。各ギャップは `concealment.gap_filled` でログに記録し、`filledSamples` に数え、`--strict` のデコードを失敗させない。解析またはデコードに失敗したフレームは、このオプションの有無にかかわらず無音として書き出され（「破損したストリーム」を参照）、その後にデコードしたアクセスユニットには同じ時間分のギャップを付けない。

**ログコード：**

`--log-format json` では、警告とエラーのレコードはすべて `code` を持つ。メッセージの文言が変わっても `code` は変わらない：

```json
{"ts":"2026-12-01T04:46:17Z","lvl":"WARN","msg":"Parse error at frame 2: CRC failed on substream_segment for substream 0. Calculated 0x31, Read 0xD3; resuming at next major sync","code":"stream.parse_error","rule":"substream.crc_mismatch"}
```

ストリームの読み取り中に該当した適合性チェックは、`verify` が報告するものと同じルール ID で記録される（例：`restart_header.invalid_seamless_branch`）。それ以外のコードは次のとおりである：

| コード | 意味 |
| --- | --- |
| `input.trailing_bytes` | 入力の末尾のバイトが完全なフレームを成さない |
| `stream.extract_error` | フレームを抽出できず、次の同期まで飛ばした |
| `stream.parse_error` | フレームを解析できない |
| `stream.decode_error` | フレームをデコードできない |
| `concealment.silence_written` | これらのエラーで失われたフレームを無音として書き出した |
| `concealment.gap_filled` | `--fill-gaps` がアクセスユニットの前に欠けていた時間を無音として書き出した |
| `evolution.protection_mismatch` | フレームが `--evo-key` による検証に失敗した |
| `bed_conform.metadata_after_probe` | Atmos メタデータが探索範囲より後に現れたため、セグメントはデコードしたままのベッドを保つ |
| `bed_conform.bed_exceeds_decoded_channels` | メタデータの示すベッドがデコードしたチャンネル数より大きいため、セグメントはデコードしたままのチャンネルを保つ |
| `bed_conform.bed_differs_from_major_sync` | メタデータの示すベッドがメジャーシンクと異なる。音声はメジャーシンクに従う |
| `bed_conform.declared_objects_without_metadata` | メジャーシンクはオブジェクトを宣言しているが、メタデータが現れなかった |
| `output.no_object_audio_metadata` | `--metadata-only` でメタデータが見つからず、何も書き出さなかった |
| `output.finalize_failed` | エラーの後、出力ファイルを完結できなかった |

`stream.extract_error`、`stream.parse_error`、`stream.decode_error` は、失敗したチェックを `rule` に示す。コマンドを終了させたエラーは、ログレベルに関係なくログの最後のレコードとなる。上記のコードが当てはまる場合はそれを持ち、それ以外は終了コードに対応するコードを持つ：`error.input`、`error.parse`、`error.decode`、`error.write`、`error.nonconformant`、`error.failure`。

**ワープモードオプション：**

`--warp-mode` オプションは、メタデータにワープモード情報がない場合の Dolby Atmos コンテンツのダウンミックス処理方法を制御する：

- `normal` - 直接レンダリング
- `warping` - ルームバランス付きの直接レンダリング
- `prologiciix` - Dolby Pro Logic IIx
- `loro` - 標準（Lo/Ro）

このオプションは、元の OAMD メタデータにワープモード情報がない場合のみ適用される。メタデータに既にワープモードが含まれている場合、このオプションは無視される。

**タイムコードのフレームレート：**

`--frame-rate` は Atmos マスターの `.atmos` ヘッダーに記録するタイムコードのフレームレートを指定する：`23.976`、`24`（デフォルト）、`25`、`29.97`、`29.97df`、`30`。マスターのタイムコードがどのレートであるかを示すだけであり、音声のリサンプリングもメタデータの時刻の付け替えも行わない。

**使用例：**
```bash
# 進捗バー付きで TrueHD ファイルをデコード
truehdd decode --progress audio.thd --output-path decoded_audio

# メタデータにワープモード情報がないコンテンツに特定のワープモードを指定してデコード
truehdd decode --warp-mode prologiciix audio.thd --output-path decoded_audio

# 利用可能なすべてのプレゼンテーションを 1 回でデコード
truehdd decode --presentation all audio.thd --output-path decoded_audio

# ffmpeg パイプからデコード
ffmpeg -i movie.mkv -c copy -f truehd - | truehdd decode - --output-path audio

# 48 kHz ストリームのステレオプレゼンテーションをデコードしながら再生
truehdd decode --presentation 0 --format pcm --output-path - audio.thd | ffplay -f s24le -ar 48000 -ch_layout stereo -
```

## ライセンス

Apache License 2.0 の下でライセンスされている。詳細は [LICENSE](LICENSE) を参照されたい。