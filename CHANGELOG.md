# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- `decode --output-path -` writes raw PCM to stdout, for a player or an encoder to read as it is decoded (#28). It needs `--format pcm` and a single presentation, and refuses object audio, `--json` and `--metadata-only`. A stream that changes its layout part way through ends the decode with exit code 6, since raw PCM cannot state the change. An output file named `-` is now reached as `./-`

## [0.8.0] - 2026-12-12

### Added
- `decode --fill-gaps` writes the time missing where a remux dropped an access unit at a seamless branch or the extractor skipped damaged frames, at most 75 ms for each join, as silence in every presentation, and the object audio metadata moves with it. Each gap is logged under `concealment.gap_filled` and counted in the new `filledSamples` field of `decode --json`. It is off by default, since a join of unrelated streams can read as such a gap by chance (#51, by @pcrlnd and @harletty)

### Changed
- `decode` takes about half the time and `verify` about a fifth: a 94 MB Atmos stream decodes in 1.5 s where it took 2.9 s, and is checked in 0.5 s where it took 2.4 s. The output is unchanged. Comes from truehd (#49, by @harletty, brought over by @pcrlnd)

## [0.7.1] - 2026-12-03

### Changed
- `verify` and `decode` no longer slow down as a stream goes on: `verify` takes about 8% less CPU time on a film of two and a half hours. Comes from truehd
- `decode --evo-key` no longer prints the expected and the read protection word of a mismatch. The expected word is a valid one for that frame under the key, which a log should not hand out

### Fixed
- `info` added up the length of every earlier segment again at each change of layout. It now keeps the time each segment starts at
- `decode` leaves out an Evolution frame that reads past the length it declares, with a warning. Its metadata lay outside what `--evo-key` checks. Comes from truehd
- `decode` took longer on each access unit the more seamless branches a stream had gone through, because it counted the whole list of them again every time. It now counts each branch once and drops it

## [0.7.0] - 2026-12-02

### Added
- The `NOTICE` also credits the `oamd` crate, whose code truehd now takes from it.
- `info --quick` reads the first ten seconds of a stream and stops, so a film on a slow or network drive is described at once. It still detects a trim, and leaves out the duration, size and average data rate, which need the whole stream
- `info --json` prints the description as one JSON object on stdout: the stream's format, the trim, and each presentation's channels, channel assignment or bed configuration, dialogue level and mix level
- `info` describes a stream that changes its layout part way through as one segment for each layout, with the access unit and the time each starts at. It used to describe the first layout only
- `decode --json` lists the segments of each presentation: where each starts in the stream, its length, its channels with the bed channels and objects among them, and its files
- With `--log-format json`, every warning and error record carries a `code` that stays the same when its message is reworded. A conformance check is logged under the rule id `verify` reports, and the README lists the other codes. A frame lost to an error also names the check that failed, in `rule`
- With `--log-format json`, the error a command ends with is the last record of the log, with a code, at any log level. It used to be a plain `Error:` line there
- With `--log-format json`, `decode --progress` writes a progress record to the log about twice a second, on a terminal or not and at any log level. It carries the frames, samples and seconds decoded, the sampling rate, and the total frames where they were counted. No command draws a bar over a JSON log any more

### Changed
- `decode --bed-conform` lays a segment out around the 7.1.2 bed from its first access unit where the major sync declares the objects, as every Atmos stream seen does. Nothing is held back to probe for metadata there, and `--probe-range` only applies to a stream that does not declare them
- `decode --progress` writes its progress as log lines when the plain log does not go to a terminal. It used to count the frames first and then show nothing there
- Dropped the `chrono` build dependency, which RustSec now lists as unmaintained (RUSTSEC-2026-0543), and the fourteen crates only it pulled in. The build date in `--version` reads as before
- `decode` takes about 10% less time on an Atmos stream. Comes from truehd (#42, by @superuser404notfound)

### Fixed

#### Stream changes and segments
- `decode` wrote wrong audio for the rest of a stream that turns to another presentation layout with the same number of substreams, as where one Atmos title follows another. Comes from truehd
- `decode` lost the start of the new stream where the substream count changes, as where a disc turns from 5.1 to Atmos. Up to two major sync periods were dropped or written as silence. Comes from truehd
- `decode` starts a new segment when the sampling rate or channel count changes on its own. The rest used to go into the same file, under a header that no longer described it
- `decode` wrote the CAF file of such a segment without a channel layout when the channel assignment changed under the same `substream_info`. Comes from truehd
- `decode` starts the new segment at the next access unit decoded when the first one of a changed stream fails to decode. It used to carry on in the old file
- A segment's files share one base name, numbered by the access unit where the segment starts in the stream, and the DAMF header names them. A segment that turns to Atmos after a restart used to be written under three names (#48)
- `decode` wrote the same 40 samples twice where the stream after a seamless branch opens at the output time of the access unit before it, with a step at the join. It only left the second one out when both decoded alike, which they seldom do on an Atmos title. Comes from truehd (found by @harletty)
- `decode` and `verify` no longer report a FIFO underrun on every access unit after a change of presentation layout. Comes from truehd
- `decode` and `verify` no longer report a seamless branch at every major sync after the first branch of a stream that had already restarted. Comes from truehd
- `decode` and `verify` no longer report a fixed-rate mismatch on every access unit after a stream restart. Comes from truehd
- `verify` no longer reports lossless check faults at a splice the buffer-model conditions reject. Comes from truehd

#### Atmos output and `--bed-conform`
- `decode --bed-conform` wrote no audio for a stream or segment that ended inside the probe range without Atmos metadata, such as any short presentation 3 without objects. The access units the probe holds are now written when the segment ends
- `decode --bed-conform` damaged the `.atmos.audio` of a segment whose Atmos metadata first arrived after the probe range. Such a segment now keeps its decoded bed, with a warning that names `--probe-range`
- `decode --bed-conform` probed a segment after the first for a single access unit once the stream was past the probe range. Each segment is now probed for the whole range
- `decode --bed-conform` could crash, or write channels from the wrong samples, when the Atmos metadata declares a bed with more channels than presentation 3 decodes. Such a segment now keeps its decoded channels, with a warning
- `decode` writes an Atmos program that has objects and no bed. It used to stop with "multiple bed instances are not supported"
- `decode` left `.atmos.metadata` invalid, with a second header, after an Atmos metadata payload that describes no object
- `decode` wrote two wrong values into `.atmos.metadata`: the `depthFactor` of a screen-anchored object for the two larger codes, now 1.0 and 2.0, and the `gain` of an object that repeats an inactive object's, now `-inf`. Comes from `oamd` 0.1.2
- `decode` skips Atmos metadata it cannot read, with a warning, where it used to write silence on every presentation up to the next major sync. `--strict` still fails. Comes from truehd

#### Decoding
- `decode` wrote stereo by default, and wrong audio with `--presentation 2`, for a stream of two substreams whose 6-channel presentation is its stereo one and whose 8-channel presentation is not. Comes from truehd
- `decode` wrote silence for a presentation requested together with a higher one that is a copy of a lower one, as `--presentation 1,2` on a stream whose 8-channel presentation is its stereo one. Comes from truehd
- A stream whose major sync carries `extra_channel_meaning` without an Atmos presentation failed its major sync CRC and decoded to nothing. Comes from truehd
- `decode` wrote one channel of silence for a stereo stream that sets the `extended_substream_info` bits, which are undefined there. Comes from truehd
- `decode` ran a few samples long on a stream whose last access unit carries a major sync. Comes from truehd
- `decode` could write wrong samples for a stereo, 5.1 or DVD-Audio substream that scales its dither noise, which no stream seen so far does. Comes from truehd

#### Damaged streams
- A major sync, restart header, block or terminator declaring more than the format has room for crashed `decode`, `info` and `verify`. It is now handled as any other damaged access unit. Comes from truehd (#45, reported by @Angel2mp3)
- `decode` could write noise after a second damaged access unit, when a major sync failed to decode while it was already looking for one. The access units after it are now written as silence up to the next major sync
- `decode --strict` stops at an access unit the extractor rejects. It used to finish the 64 KiB it was reading first, and so wrote audio from past the loss before failing
- `decode` warns when the input ends part way through a frame, and fails under `--strict` (#46, reported by @Angel2mp3)
- `decode` warns when it stops at an access unit too short for its own header. Comes from truehd
- `verify` reports an access unit whose header fails the parity check as `extract.parity_check_failed`. It used to pass over the access units lost there, and could call the stream conformant. Comes from truehd (#45, reported by @Angel2mp3)
- `verify` reports an Evolution frame that runs past the end of its extra data as `extra_data.evo_frame_overrun`, where it used to report an unrelated end of input. Comes from truehd
- The `verify` summary of a damaged stream covers the whole stream. It used to cover only what followed the last access unit that failed. Comes from truehd

#### Input
- `decode` reads `/dev/stdin`, a process substitution or a named pipe given as the input path. It used to read the whole input once to count frames, which left nothing to decode. The count is now made only for a progress bar over a regular file (#28)

#### `info`
- `info` describes each presentation from the substreams the presentation map gives it. A presentation that is a copy of a lower one could be shown with another presentation's channel count and levels
- `info` showed the 2-channel presentation's channel format and Surround EX flag on the 6-channel one, and neither on the 8-channel one. Each presentation now shows its own
- `info` crashed on a stream whose first access unit has a substream that does not open with a restart header. It now leaves out that presentation's channel count
- `info` and `decode --json` panicked when the reader of their output had gone, as in `truehdd info audio.thd | head`. The command now ends there with exit code 6 and no message
- `info --strict` exits with code 4 when the stream cannot be parsed. It used to exit with 3, the code for input that cannot be read

#### `verify`
- `verify --progress` left a copy of its spinner line above every finding on a terminal. Each line was sent to the terminal after the spinner had been drawn again

## [0.6.3] - 2026-11-14

### Added
- Added a `NOTICE` with `truehd` attribution; binary release archives now include it and the existing `LICENSE`.

### Changed
- Updated dependencies (clap, crossbeam, log, serde_json)

### Fixed
- `decode` wrote the padding that completes a stream's last access unit, up to 39 samples at 48 kHz, and counted it in `--json`. Output now ends on the stream's last sample. Comes from truehd
- `decode` now includes the OAMD block offset in exported DAMF timestamps. Events with a nonzero block offset were previously written too early.
- `decode` no longer warns of a FIFO underrun on every access unit after recovering from a damaged one. `verify` never did. Comes from truehd
- `decode` writes silence in place of access units it cannot parse or decode, where it used to leave them out and move everything after them earlier. `--json` counts them as `concealedFrames`, and `frames` includes them
- `decode` no longer reports success when it could not decode a single access unit, as with an empty file, bytes that are not TrueHD, or a stream whose only major sync is damaged. It used to write nothing and exit 0; it now exits 4, as `verify` already did
- `verify` no longer reports `hires_output_timing` faults at a splice the buffer-model conditions reject. Nothing was wrong with the audio. Comes from truehd

## [0.6.2] - 2026-09-15

### Fixed
- Reading a stream from a pipe could extract nothing at all. `decode -` hands each read straight to the extractor, and a pipe may deliver fewer than 24 bytes at a time, which the extractor could not lock on to; input arriving in pieces also lost the stream's timestamp. Both come from truehd 0.7.2. Reading a file is unaffected, since those reads are 64 KiB

## [0.6.1] - 2026-08-15

### Fixed
- `decode` no longer writes an Atmos event where the stream only restated the metadata already in force. An encoder that has no fresh object metadata to send re-emits the last payload with its update timing zeroed, which changes nothing about the objects but does change the ramp length, and a ramp was enough to bring the whole event back with a new sample position. Any gap long enough to trigger a restatement gained an event the source never had, once per object. A payload whose timing is entirely zero and whose values all match the previous one is now written as nothing at all. A restatement that does move an object is still an event

## [0.6.0] - 2026-08-11

### Added
- `decode --frame-rate <23.976|24|25|29.97|29.97df|30>` records a timecode frame rate in the Atmos master, which was fixed at 24. It states what rate the master's timecode is in and nothing else: no audio is resampled and no metadata is retimed, so a master authored at one rate does not become a master at another by relabelling it
- `decode --format w64` states the channel layout as a `dwChannelMask`, in the extensible form, where the decoded order is one a mask can describe. A mask names the speakers and the header then implies their order, ascending by bit, so an order that does not ascend cannot be stated: a DVD-Audio 5.1 presentation, whose surrounds precede its centre, and an 8-channel presentation, whose sides precede its backs, are written as before with no mask rather than a wrong one. Samples are never reordered to fit a mask
- `verify` reports a stream that ends part way through an access unit. The extractor hands over whole access units and waits for the rest of a partial one, which is right at a chunk boundary and wrong at the end of the input, so a file cut mid-access-unit verified clean: everything before the cut parses, nothing says the rest was never read. The bytes left over at the end are now measured, and a stream carrying any is `UNPARSEABLE`, exit 4. How much of the stream is missing cannot be known, so the message states where the input stopped rather than how much it lost. A stream ending where an access unit does is unaffected
- `truehdd verify <input>` parses a whole stream and reports every conformance check that fires, rather than stopping at the first like `decode --strict` does. Each diagnostic prints its rule ID, severity, access unit and byte.bit position, followed by a summary with a per-rule tally, the stream's format and FIFO peaks against their caps, and a verdict
- `verify --fail-on <fatal|error|warning|info>` sets the worst severity that still exits 0, default `error`. A stream that parses but violates a rule at or above it exits with the new code 7; a stream that cannot be parsed to its end exits 4
- `verify --max-per-rule <N>` stops printing after N diagnostics of one rule, default 20, `0` for no limit. Every diagnostic is counted whatever the limit, so the tally, the summary and the exit code do not change with it. Each limited rule prints one line naming how many were shown and suppressed and the first and last access unit
- `verify --json` writes JSON Lines: one object per diagnostic, one per rate-limited rule, and a final summary object
- `verify --summary-only` prints the summary alone
- The global `--strict` acts as `--fail-on warning` under `verify`. It does not lower the parser's fail level as it does under `decode` and `info`, which would end the access unit at the first warning and hide every check after it
- `verify` silences the library's own logging, which would otherwise print every check a second time and bury the report. `--loglevel debug` or higher restores it
- `verify` reports the maximum data rate and the access unit it peaked at, the maximum FIFO latency, access-unit size, and a per-substream table of depth against the depth allowed for that substream. A substream whose channel span is empty carries no channel but still carries headers, and is allowed a flat 5000 bytes for them. The FIFO totals are broken into the stream's own bytes plus overhead, and labelled by the decoder each one belongs to, each summing only the substreams that decoder's presentation is made of. A decoder the stream does not carry reports no depth: a DVD-Audio stream whose only substream is six-channel has no two-channel decoder, and says so
- `verify` lists every branch point, where the stream's timing restarts as a splice leaves it: the access unit, its byte offset, its place in the running time, the advance it asks for, and whether it is seamless. A branch that is not names which of the buffer-model conditions it broke: advance step, FIFO duration, the 75 ms limit or the peak data rate. A stream with no splice in it reports no section rather than a zero
- `verify` reports which disc formats the stream is legal for: DVD-Audio, HD DVD-Video and BluRay. Substream 0 must restart on 0x31EA and every presentation must number its channels without a gap or an overlap, or the stream is legal for none of them. At 176.4 and 192 kHz the channel counts are what decide it, BluRay allowing six and HD DVD-Video two, measured both from the declared channel assignment and from the substreams themselves; BluRay does not admit 44.1, 88.2 or 176.4 kHz at all, and takes no DVD-Audio stream. A DVD-Audio stream's own verdict also rests on its 6-channel downmix not clipping, which no parse can settle, so the row states that condition rather than guessing. A stream no format admits is reported as `CONFORMANT, NOT DISC-AUTHORABLE` and still exits 0: the disc rules are not the codec rules, and such a stream decodes correctly and is legal in a file, so it is a state of its own rather than the error an encoder raises when asked to author it
- `decode --evo-key` verifies Evolution frame protection against a supplied HMAC-SHA-256 key, given as hex or as `@FILE`. Mismatches warn and are counted as `evoChecked` and `evoFailed`, or abort under `--strict`

### Fixed
- `info` and `verify` disagreed about how to print the same three things. The format sync is now named and then given in hex in both, `FBA (F8726FBA)`, where `info` printed the bare word; every byte offset is upper-case hex in both the tables and the diagnostic lines, where the two differed in case; and a branch offset is no longer padded to eight digits, which invented leading zeros under 4 GB and stopped being uniform over it. Offsets have always been 64-bit, so a stream past 4 GB reports the right value and its column simply widens
- The CAF `chan` chunk was written without its channel-description count, four bytes every reader expects between the layout tag and the descriptions. The chunk was therefore malformed and the layout ignored altogether: Core Audio reported "no channel layout" for every file this ever wrote. The chunk is now written per the specification, so the layout is read, and the unused bitmap field is zero instead of a stray bit. Only the chunk changes; the PCM payload of every output is byte-identical
- `decode --format caf` picked the channel layout tag from the channel count alone, so it described a layout the samples were not in. A DVD-Audio (FBB) 5.1 stream decodes as `L R Ls Rs C LFE` and was tagged `MPEG_5_1_A` (`L R C LFE Ls Rs`), which routes centre to the surrounds on a player that honours the tag; it is now `MPEG_5_1_B`. An 8-channel TrueHD presentation decodes as `L R C LFE Ls Rs Lb Rb` and was tagged `MPEG_7_1_A`, whose last pair is a front centre pair, putting the rear surrounds in front of the listener; it is now `MPEG_7_1_C`. The tag now comes from the channel labels the decoder reports, an order no standard tag names is written as channel descriptions, and an order the stream does not state leaves the file without a layout rather than with a guess. Samples are never reordered to fit a tag
- `info` printed no channel order at all for a DVD-Audio (FBB) presentation, where a TrueHD one prints `Channel assignment`. It now prints the same line, from the same channel labels the audio writer describes the file with, so the two cannot disagree. A presentation whose order is not known prints nothing
- `decode` with the default `--presentation max` wrote a one-channel file of wrong PCM for a DVD-Audio (FBB) stream that declares a single decodable substream. The presentation map was derived by the FBA rules, which invented presentations the stream does not have, and the decode resolved to one of them. The default now decodes the presentation the stream declares
- `info` reported the FBA `channel_meaning` fields for a DVD-Audio stream, which put an entirely different structure in those 64 bits, so dialogue and mix levels came out of bits that mean nothing of the sort. It now lists only the presentations FBB declares, without the FBA per-presentation metadata that syntax does not carry. The FBB block those bits really hold is parsed but not printed: outside `hdcd_process` its fields have no reading this crate can demonstrate, and raw values under their bitstream names told a reader nothing
- `info` reported nothing at all about trimming when a stream carries no high-resolution timing field, which reads the same as a stream that signals no trim. It now says the field is not signalled, so "starts at zero" and "does not say" are distinguishable
- Building the Dolby Atmos metadata panicked on three OAMD shapes it does not yet handle: multiple object info blocks, multiple bed instances, and intermediate spatial format objects. Each now reports what is unsupported, and the decode exits 6 with output files finalized instead of aborting. Streams that decoded before are unaffected. This affected every version

## [0.5.3] - 2026-08-04

### Fixed
- Decoding a stream that does not carry the requested presentation wrote no output at all and still reported success. The default `--presentation max` asks for index 3, so any stream with fewer than four substreams — a plain stereo or 5.1 TrueHD stream, for example — logged `Presentation 3 is not available, using presentation 0`, then finished with `0 frames, 0 samples` and exit code 0 without creating a file. An explicit `--presentation` naming an absent index behaved the same way. Output is byte-identical to 0.4.0 again. This affected 0.5.0 through 0.5.2

## [0.5.2] - 2026-08-04

### Fixed
- Decoding Atmos without `--bed-conform` wrote an audio file header that understated the channel count by the number of bed channels, while the PCM payload still carried every channel. An LFE-only bed with 11 objects produced a CAF declaring 11 channels for 12-channel interleaved data, so every frame boundary but the first fell in the wrong place and Dolby Atmos tooling rejected the master (#29). The count now comes from the decoded count, so a bed assignment naming more channels than the presentation carries cannot skew it either
- An output path whose name contains a dot lost everything after the last dot when the audio and metadata extensions were added, so `--output-path Movie.2024.1080p` wrote `Movie.2024.atmos.audio` while the Dolby Atmos master header referenced `Movie.2024.1080p.atmos.audio`, leaving the master incomplete. Non-Atmos output was misnamed the same way (`Movie.2024.caf`). This affected 0.5.0 and 0.5.1

The channel count fix is @sven-pke's, from #29.

## [0.5.1] - 2026-08-01

### Fixed
- `cargo install truehdd` failed to compile because the version string required git metadata that a published crate does not carry; builds outside a checkout now report the package version. This affected every published version

## [0.5.0] - 2026-08-01

### Added
- `--presentation` accepts a list (`0,1,3`), `all`, or `max` in addition to a single index; multiple presentations decode in a single pass with shared extraction and parsing, writing one output per presentation with `_p{index}` filename suffixes
- Extraction, parsing and decoding run on separate threads
- Decode now recovers from mid-stream corruption: after a parse or decode failure, both stages reset in lockstep and resume at the next major sync instead of continuing on damaged state
- `--metadata-only` writes the Dolby Atmos master header and metadata without the audio file (#10)
- `--json` prints a result summary on stdout listing the files written per presentation, along with frame, sample, skipped-frame and seamless-branch counts, including branch points that fail the buffer-model checks
- Exit codes now identify the failing stage: 3 input, 4 parse, 5 decode, 6 write
- `--probe-range` sets how many access units are probed for Atmos metadata when `--bed-conform` is used (default 12000)

### Changed
- Minimum supported Rust version for building the CLI is now 1.95.0
- Updated dependencies (clap 4.6, vergen-gitcl 10, darling 0.24 with syn 3 in truehdd-macros)
- Decode pipeline errors now travel in-band with the data: failures report the originating stage (input/parse/decode/write) instead of always "Write error", and output file headers are finalized even when decoding fails, keeping partial output playable
- The default `--presentation` is now spelled `max`; it requests the same presentation as the previous default of `3`, including the fallback used when a stream has no presentation 3
- **BREAKING**: `--format` now applies to whichever presentation is written, except presentation 3 which always uses CAF; it was previously ignored whenever presentation 3 was requested, so a stream without presentation 3 produced CAF regardless of the option
- **BREAKING**: `--strict` treats frames the extractor had to skip as a failure, so it now exits non-zero on input it previously accepted

### Fixed
- The presentation list parser failed to build on Windows, where an extra `FromIterator` implementation made the element type ambiguous
- Errors are reported on stderr even when logging is turned off
- DAMF YAML no longer corrupts file references containing double spaces, `- ` or single quotes, and keeps quoting for names that need it so the output stays valid YAML (#17, #18)
- Fields in `--log-format json` output are escaped, so paths and messages containing quotes no longer break the JSON
- Removed a shutdown race that could report success after an unreported pipeline error

The DAMF YAML fix above builds on @nekno's report and first fix in #18.

## [0.4.0] - 2025-08-15

### Added
- Handle substream info changes that cause channel count changes by creating segmented output files with `_{AU_index}` suffix

## [0.3.0] - 2025-08-12

### Added
- `--warp-mode` option to specify warp mode when not present in metadata

## [0.2.0] - 2025-08-12

### Added
- Wave64 (w64) format support for audio output with `.wav` extension
- `--bed-conform` flag for Dolby Atmos content to conform bed channels to 7.1.2 layout

### Changed
- **BREAKING**: `--format` option is now ignored for presentation 3, which always uses CAF format
- DAMF header files are now created immediately when Atmos is detected rather than at the end of processing
- Build timestamps now respect SOURCE_DATE_EPOCH for reproducible builds (thanks @al3xtjames)

### Fixed
- Corrected bed channel assignments for 7.1.2 configuration in Atmos content

## [0.1.3] - 2025-08-03

### Fixed
- Atmos output files now get correct extensions when OAMD is detected after initial file creation
- PCM format files are properly wrapped with CAF headers when Atmos content is discovered
- Resolved format corruption where PCM files contained CAF data due to late Atmos detection

## [0.1.2] - 2025-07-22

### Changed
- Connect `--strict` mode to level-based error handling
- Add GNU Linux targets to CI for better performance

## [0.1.1] - 2025-07-21

### Fixed
- Fixed incorrect field mapping for `front_back_balance_listener` in DAMF output
- Fixed example usage in documentation

## [0.1.0] - 2025-07-21

### Added
- Initial release
