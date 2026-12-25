# truehdd
[![CI](https://github.com/truehdd/truehdd/workflows/CI/badge.svg)](https://github.com/truehdd/truehdd/actions/workflows/ci.yml)
[![Artifacts](https://github.com/truehdd/truehdd/workflows/Artifacts/badge.svg)](https://github.com/truehdd/truehdd/actions/workflows/release.yml)
[![Github all releases](https://img.shields.io/github/downloads/truehdd/truehdd/total.svg)](https://GitHub.com/truehdd/truehdd/releases/)

用于解码 Dolby TrueHD 音频流的命令行工具。

**语言:** [English](README.md) | 简体中文 | [日本語](README.ja.md)

> ⚠️ **实验性软件** 
> 
> 本工具仅供研究开发使用，不适用于生产环境或终端用户播放系统。
> 
> 💡 **功能建议**  
> 
> 如有功能改进建议，欢迎通过 issue 或 discussion 反馈。

## 项目简介

`truehdd` 基于 [truehd](truehd/) 库构建，为 Dolby TrueHD 音频流提供命令行解码方案。
它同样可以读取 DVD-Audio 所用的 Meridian Lossless Packing 流，并通过 `verify` 按一致性规则检查两者。

## 安装配置

### 源码编译

运行环境要求：Rust 1.95.0 或更新版本

```bash
git clone https://github.com/truehdd/truehdd
cd truehdd
cargo build --release
```

编译后的可执行文件位于：`target/release/truehdd`

## 使用说明

```
truehdd [全局选项] <子命令>

子命令:
  decode    解码 TrueHD 流为 PCM 音频
  info      分析并显示流信息
  verify    按一致性规则检查 TrueHD 流
  help      显示帮助信息

全局选项:
      --loglevel <LOGLEVEL>         设置日志级别 [默认: info]
                                    [可选值: off, error, warn, info, debug, trace]
      --strict                      严格模式（遇到警告即停止）
      --log-format <LOG_FORMAT>     日志输出格式 [默认: plain]
                                    [可选值: plain, json]
      --progress                    操作期间显示进度条
  -h, --help                        显示帮助
  -V, --version                     显示版本
```

## 子命令

### `info` - 流分析

分析 TrueHD 流的结构特征，输出详细的技术参数信息而不执行解码操作。

**用法：** `truehdd info [选项] <输入文件>`

```
参数:
  <输入文件>  TrueHD 码流文件

选项:
      --loglevel <LOGLEVEL>      设置日志级别 [默认: info]
                                 [可选值: off, error, warn, info, debug, trace]
      --quick                    只读取开头十秒（不测量时长）
      --json                     在标准输出打印机器可读的描述
      --strict                   将警告视为致命错误（遇到第一个警告即失败）
      --log-format <LOG_FORMAT>  日志输出格式 [默认: plain] [可选值: plain, json]
      --progress                 显示操作进度条
  -h, --help                     显示帮助信息
```

**使用示例：**
```bash
# 分析 TrueHD 文件结构
truehdd info movie.thd

# 根据开头十秒显示流信息
truehdd info --quick movie.thd

# 同样的内容，供程序读取
truehdd info --quick --json movie.thd
```

`--quick` 在读完流的开头十秒（12000 个访问单元）后停止。这足以描述流并检测裁剪，而不必读完整部影片。时长、大小和平均数据率需要整个流，因此不会给出；此后发生的变化也不会被发现。

如果流在中途改变布局，例如 5.1 的片头之后接 Atmos，则每种布局描述为一个分段，并给出该分段开始的访问单元和时间。

**机器可读输出：**

`--json` 在标准输出打印一个对象，代替文字报告。下面的例子只保留了对象表现：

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

使用 `--quick` 时 `complete` 为 `false`，此时 `duration` 为 `null`，最后一个分段只统计已读取的帧。`duration` 和 `startTime` 的单位为秒，`peakDataRate` 的单位为 kbps。`rejectedFrames` 表示被提取器拒绝的候选帧数。当流未标示裁剪，或在已读取的范围内未标示时，`trimmedSamples` 为 `null`。表现的 `type` 为 `copy`、`downmix` 或 `independent`，其来源表现记在 `of` 中。表现 0 至 2 给出 `channelAssignment`，对象表现给出 `bedConfiguration`，其 `channels` 为元素数。

### `verify` - 一致性检查

解析整个流，报告所有触发的一致性检查，而不是在第一个问题处停止。每条诊断都会给出规则 ID、严重级别、访问单元以及 byte.bit 位置；随后的摘要包含按规则统计的数量、流的格式、FIFO 峰值与其上限的对比、拼接留下的分支点、该流可用于哪些光盘格式，以及最终判定。

一个流可以是合规的码流，却不被任何光盘格式接受。这种情况报告为 `CONFORMANT, NOT DISC-AUTHORABLE`，退出码为 0：光盘规则与编解码器规则是两套不同的规则。

**用法：** `truehdd verify [选项] <输入文件>`

```
参数:
  <输入文件>  TrueHD 码流文件（使用 "-" 读取标准输入）

选项:
      --fail-on <SEVERITY>       仍以 0 退出的最严重级别 [默认: error]
                                 [可选值: info, warning, error, fatal]
      --max-per-rule <N>         同一规则的诊断打印到此数量后不再打印；
                                 0 表示全部打印 [默认: 20]
      --json                     每行输出一个 JSON 对象，代替文字报告
      --summary-only             仅输出摘要
      --loglevel <LOGLEVEL>      设置日志级别 [默认: info]
                                 [可选值: off, error, warn, info, debug, trace]
      --strict                   将警告视为致命错误（遇到第一个警告即失败）
      --log-format <LOG_FORMAT>  日志输出格式 [默认: plain] [可选值: plain, json]
      --progress                 显示操作进度条
  -h, --help                     显示帮助信息
```

**使用示例：**
```bash
# 按一致性规则检查流
truehdd verify movie.thd

# 将警告及以上视为失败
truehdd verify --fail-on warning movie.thd

# 每条诊断输出一个 JSON 对象，便于工具处理
truehdd verify --json movie.thd
```

### `decode` - 音频解码

解码 TrueHD 流为 PCM 音频。

**用法：** `truehdd decode [选项] <输入文件>`

```
参数:
  <输入文件>  TrueHD 码流文件（使用 "-" 读取标准输入）

选项:
      --output-path <PATH>       音频和元数据文件的输出路径；"-" 表示将原始 PCM 写入标准输出，
                                 需要 --format pcm，且只能选择 0 至 2 中的一个表现
      --format <FORMAT>          音频输出格式（表现索引 3 始终使用 CAF 格式）
                                 [默认: caf] [可选值: caf, pcm, w64]
      --presentation <SELECTION> 要解码的表现：索引 (0-3)、列表 (0,1,3)、"all"，
                                 或 "max" 表示可用的最高表现 [默认: max]
      --no-estimate-progress     禁用进度估计
      --bed-conform              为 Atmos 内容启用声床适配
      --metadata-only            仅输出对象音频元数据，跳过 PCM 输出
      --fill-gaps                将无缝分支处缺失的时间（每处至多 75 ms）以静音写出
      --json                     在标准输出打印机器可读的结果摘要
      --warp-mode <WARP_MODE>    指定元数据中不存在时的环绕声像延展 (warp) 模式
                                 [可选值: normal, warping, prologiciix, loro]
      --frame-rate <RATE>        写入 Atmos 母版的时间码帧率 [默认: 24]
                                 [可选值: 23.976, 24, 25, 29.97, 29.97df, 30]
      --probe-range <PROBE_RANGE>
                                 使用 --bed-conform 时探测 Atmos 元数据的访问单元上限，
                                 仅用于主同步未声明对象的流 [默认: 12000]
      --evo-key <KEY>            使用此 HMAC-SHA-256 密钥校验 Evolution 帧保护，
                                 以十六进制或内含十六进制的 @FILE 给出
      --loglevel <LOGLEVEL>      设置日志级别 [默认: info]
      --strict                   将警告视为致命错误（遇到第一个警告即失败）
      --log-format <LOG_FORMAT>  日志输出格式 [默认: plain]
      --progress                 显示操作进度条
  -h, --help                     显示帮助信息
```

**输出文件结构：**

默认情况下，选择最大可用的表现索引进行解码。
指定 `--output-path` 参数后，根据音频流类型生成对应文件：

- **通道表现：** 以下文件之一，表现索引为 0、1 或 2
  - `output.caf` - Core Audio 格式封装的 PCM 数据
  - `output.pcm` - 原始 PCM 数据（需指定 `--format pcm`）
  - `output.wav` - Wave64 格式（需指定 `--format w64`）


- **对象表现：** Dolby Atmos 母版文件，表现索引为 3（如果存在）
  1. `output.atmos` - 表现的基本信息
  2. `output.atmos.audio` - 所有声床和对象的 PCM 数据，采用 Core Audio 格式
  3. `output.atmos.metadata` - 静态和动态信号的 3D 位置坐标

  **注意：** 表现索引 3 无视 `--format` 选项，始终使用 CAF 格式。使用 `--bed-conform` 将声床通道转换为 7.1.2 布局。


- **多个表现：** 当选择列表、`all` 或多个表现时，每个输出文件都会带上表现索引后缀，例如 `output_p1.caf` 与 `output_p3.atmos`；即使实际只存在一个表现也是如此。所选表现在一次解码中完成，共用各子流之间重叠的运算。

**标准输出：**

`--output-path -` 在解码的同时将音频写入标准输出，供其他程序读取。内容与 `.pcm` 文件相同，均为原始 PCM，因此需要 `--format pcm`，并且须另行告知读取方采样率与声道；二者会在标准错误输出的日志中给出。只能写出一个表现，且不能与 `--json` 或 `--metadata-only` 同时使用。

对象音频必须附带元数据，因此无法写入标准输出。只要流中含有对象音频，默认选择就会选中它，所以对 Atmos 流应指定表现 0、1 或 2。原始 PCM 也无法表示布局的变化：若采样率、声道或声道顺序在流的中途改变，则写出此前的音频后以退出码 6 结束。读取方关闭管道时，同样以该退出码结束，且不输出任何信息。

**仅输出元数据：**

`--metadata-only` 仅为对象表现写出 `.atmos` 头文件与 `.atmos.metadata`，跳过音频文件，便于在不产生大量 PCM 数据的情况下查看或收集元数据。元数据与完整解码的结果完全一致。`.atmos` 头文件中仍会写明其跳过的音频文件名，因此得到的是一组元数据，而非可直接加载的母版。若某个表现不含对象音频元数据，则不会写出任何文件。

**Evolution 帧保护：**

Evolution 帧携带保护字，内容为对访问单元及该帧本身计算的截断 HMAC-SHA-256。校验需要编码器所用的密钥，而该密钥并未内置，因此 `--evo-key` 接受十六进制形式的密钥，或以 `@FILE` 指定一个内含十六进制密钥的文件。不指定时不做任何校验。校验不符默认视为警告并计入摘要；使用 `--strict` 时，第一次不符即中止解码。不含 Evolution 帧的流会报告已校验 0 帧，而不是失败。

**机器可读输出：**

指定 `--json` 后，解码结束时会在标准输出打印一个结果对象，调用程序无需猜测生成了哪些文件：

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

中途改变布局的流会按分段分别写成各自的一组文件，`segments` 列出这些分段：该分段在流中开始的访问单元和时间（秒）、长度，以及它自己的文件。不含对象音频元数据的分段，其 `bedChannels` 和 `objects` 为 `null`。一个分段可能与前一个分段属于不同的表现，例如 5.1 变为 Atmos 时，因此需要完整时间线的调用方应读取所有表现的分段。

`channels` 在通道数未知前为 `null`。`skippedFrames` 表示提取器无法使用并重新同步跳过的帧数。`concealedFrames` 表示因无法解析或解码而改以静音写出的帧数，这些帧也计入 `frames`。`branches` 表示符合解码器缓冲模型的无缝分支点数量，`invalidBranches` 表示不符合的数量；后者属于一致性问题，不会改变解码得到的采样。`filledSamples` 是 `samples` 中由 `--fill-gaps` 以静音写出的部分，按码流计一次，与表现的数量无关；不使用该选项时为 0。`version` 是程序的版本，不随字段增减而变化。日志始终输出到标准错误，因此标准输出只包含该对象。如需机器可读的日志，请使用 `--log-format json`。

与 `--log-format json` 同时使用时，`--progress` 不再绘制进度条，而是大约每秒两次向日志写入一条记录，无论是否在终端，也无论日志级别：

```json
{"ts":"2026-11-30T05:12:01Z","lvl":"INFO","msg":"Decoded 26240 frames (00:00:21.867)","event":"progress","frames":26240,"samples":1049600,"sampleRate":48000,"time":21.867,"totalFrames":605459}
```

`time` 是到目前为止已解码的流的秒数，`samples` 是相应的采样数，包括 `--fill-gaps` 写出的静音。`sampleRate` 是最近一个访问单元的采样率，因此采样率中途变化时应以 `time` 为准。未预先统计帧数时，即管道输入或指定 `--no-estimate-progress` 时，`totalFrames` 为 `null`。

使用 plain 日志格式时，进度条只在终端上绘制。日志输出到管道或文件时，`--progress` 以相同的间隔把同一条消息 `Decoded 26240 frames (00:00:21.867)` 作为日志行写出，同样不受日志级别影响。

退出码指明失败发生在哪一阶段：

| 退出码 | 含义 |
| --- | --- |
| 0 | 成功 |
| 1 | 未分类的失败 |
| 2 | 命令行参数无效 |
| 3 | 无法读取输入 |
| 4 | 无法解析码流 |
| 5 | 无法解码音频 |
| 6 | 无法写出输出文件 |
| 7 | 码流不合规（仅 `verify`） |

使用 `--strict` 时，跳过的帧也会被视为失败。

**受损码流：**

解析或解码失败的帧会被报告，解码将从下一个主同步处恢复，而不会中止。解码开始后，以此方式丢失的帧会以静音写出，因此后续音频保持同步。若希望在首次出现问题时立即失败，请使用 `--strict`。

**缺失的时间：**

在无缝分支处丢弃了访问单元的重新封装，可能使下一个主同步的时间戳比前一个访问单元的结束时间稍晚，直接顺序播放的播放器此后会提前。损坏码流中被提取器跳过的帧也会留下同样的间隙。`--fill-gaps` 会把缺失的时间以静音写在该访问单元之前，沿用其布局，并写入所有选中的表现。对象音频元数据以及摘要和进度记录中的时间随之后移。每处衔接至多补 75 ms：更长的跳变视为另一条时间线，保持原样；重复上一个访问单元的访问单元也保持原样。码流的时间每 65,536 个采样回绕一次，因此两条无关码流的衔接可能碰巧被读作这样的间隙并同样被补上，所以该选项默认关闭。

这段静音是码流的时间，不是码流的访问单元，因此 `frames`、分段名称和 `--probe-range` 的计数与不使用该选项时相同。每处间隙都会以 `concealment.gap_filled` 记入日志并计入 `filledSamples`，且不会使 `--strict` 解码失败。解析或解码失败的帧无论是否使用该选项都会以静音写出（见“受损码流”），其后解码的访问单元不会再为同一段时间补间隙。

**日志代码：**

使用 `--log-format json` 时，每条警告和错误记录都带有 `code`，消息措辞改变时它保持不变：

```json
{"ts":"2026-12-01T04:46:17Z","lvl":"WARN","msg":"Parse error at frame 2: CRC failed on substream_segment for substream 0. Calculated 0x31, Read 0xD3; resuming at next major sync","code":"stream.parse_error","rule":"substream.crc_mismatch"}
```

读取码流时触发的一致性检查以其规则 ID 记录，即 `verify` 报告的那个，例如 `restart_header.invalid_seamless_branch`。其余代码如下：

| 代码 | 含义 |
| --- | --- |
| `input.trailing_bytes` | 输入末尾的字节不构成完整的帧 |
| `stream.extract_error` | 无法提取帧，已跳过直至下一个同步点 |
| `stream.parse_error` | 帧无法解析 |
| `stream.decode_error` | 帧无法解码 |
| `concealment.silence_written` | 因上述错误丢失的帧已以静音写出 |
| `concealment.gap_filled` | `--fill-gaps` 已将访问单元之前缺失的时间以静音写出 |
| `evolution.protection_mismatch` | 帧未通过 `--evo-key` 要求的校验 |
| `bed_conform.metadata_after_probe` | Atmos 元数据在探测范围之后才出现，该分段保留解码得到的声床 |
| `bed_conform.bed_exceeds_decoded_channels` | 元数据指定的声床大于解码得到的通道数，该分段保留解码得到的通道 |
| `bed_conform.bed_differs_from_major_sync` | 元数据指定的声床与主同步不同，音频以主同步为准 |
| `bed_conform.declared_objects_without_metadata` | 主同步声明了对象，但没有元数据出现 |
| `output.no_object_audio_metadata` | `--metadata-only` 未找到元数据，未写出任何文件 |
| `output.finalize_failed` | 出错后无法完成输出文件 |

`stream.extract_error`、`stream.parse_error` 和 `stream.decode_error` 在 `rule` 中给出未通过的检查。使命令终止的错误是日志的最后一条记录，不受日志级别影响。上述代码适用时使用其一，否则使用与退出码对应的代码：`error.input`、`error.parse`、`error.decode`、`error.write`、`error.nonconformant` 或 `error.failure`。

**声像延展模式选项：**

`--warp-mode` 选项控制当 Dolby Atmos 内容的元数据中不包含声像延展模式信息时的降混处理方式：

- `normal` - 直接渲染
- `warping` - 带房间平衡的直接渲染
- `prologiciix` - Dolby Pro Logic IIx
- `loro` - 标准（Lo/Ro）

此选项仅在原始 OAMD 元数据缺少声像延展模式信息时生效。如果元数据中已包含声像延展模式，此选项将被忽略。

**时间码帧率：**

`--frame-rate` 设置写入 Atmos 母版 `.atmos` 头文件的时间码帧率：`23.976`、`24`（默认）、`25`、`29.97`、`29.97df` 或 `30`。它只说明母版时间码所用的帧率，不对音频重采样，也不对元数据重新定时。

**使用示例：**
```bash
# 解码 TrueHD 流并显示进度
truehdd decode --progress audio.thd --output-path decoded_audio

# 为缺少声像延展模式元数据的内容指定特定模式进行解码
truehdd decode --warp-mode prologiciix audio.thd --output-path decoded_audio

# 一次解码所有可用表现
truehdd decode --presentation all audio.thd --output-path decoded_audio

# 从 ffmpeg 管道解码
ffmpeg -i movie.mkv -c copy -f truehd - | truehdd decode - --output-path audio

# 边解码边播放 48 kHz 流的立体声表现
truehdd decode --presentation 0 --format pcm --output-path - audio.thd | ffplay -f s24le -ar 48000 -ch_layout stereo -
```

## 开源协议

本项目采用 Apache License 2.0 开源协议，详见 [LICENSE](LICENSE) 文件。