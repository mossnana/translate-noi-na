# Translate Noi Na (แปลหน่อยนะ)

Translates English text books into Thai in your terminal, and keeps technical terms in English. It also translates Thai into English as you type. It is free, has no length limit, and works offline once the model is downloaded.

```
╭ Translate Noi Na ────────────────────────────────────────── book.pdf ╮
│      \|/                Translating for you                          │
│   .(_)(_).    Eng       Passage     42 of 310                        │
│  (_ o  o _)   ~~>       Running on  Apple M1                         │
│  (_  <>  _)   Thai      Speed       22.0 tokens/s                    │
│   '(_)(_)'              Working     ■ ■ ■ ■ ■ ■ ■ ■                  │
│     d  b                                                             │
│                                                                      │
│ A blocked goroutine uses memory but no processor time.               │
│                                                                      │
│ goroutine ที่ถูกล็อกจะใช้หน่วยความจำแต่ไม่ได้ใช้เวลาในการประมวลผล              │
│                                                                      │
│ 13% ██████░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░ about 25 min left │
│ q stop                                                               │
╰──────────────────────────────────────────────────────────────────────╯
```

## Build

You need Rust 1.89 or newer. The first build compiles llama.cpp, so it takes a few minutes.

| System | Also needed |
|---|---|
| macOS | `xcode-select --install` and CMake |
| Windows | Visual Studio Build Tools with the C++ workload, CMake and LLVM (libclang) |
| Linux | `sudo apt install build-essential cmake clang libclang-dev` |

```
cargo install --path .
```

On Apple silicon the GPU is used automatically. On other systems choose a GPU build, or leave the feature out to run on the CPU:

| GPU | Command | Also needed |
|---|---|---|
| NVIDIA | `cargo install --path . --features cuda` | CUDA Toolkit |
| Any with Vulkan | `cargo install --path . --features vulkan` | Vulkan SDK |

## First run

The translation model is not in this repository or in the program. Download it once (2.5 GB):

```
translate-noi-na --fetch-model
```

An interrupted download continues when you run the command again. The file is checked and kept here:

| System | Folder |
|---|---|
| macOS | `~/Library/Application Support/translate-noi-na` |
| Windows | `%LOCALAPPDATA%\translate-noi-na` |
| Linux | `~/.local/share/translate-noi-na` |

This is the only command that uses the network. For a computer without internet, copy this folder from one that has it. If Ollama already holds the same model file, it is used from there and nothing is downloaded.

## Use

```
translate-noi-na book.pdf
translate-noi-na book.pdf --pages 10-40
translate-noi-na book.pdf -o book.th.md
translate-noi-na notes.md -o -
```

Without `-o`, the result is saved beside the input as `book.th.txt`. Existing files are only replaced with `--force`.

| Output | Contents |
|---|---|
| `.txt` or `-` (stdout) | Text only. Code and formula blocks are left out |
| `.md` | Headings, lists, tables, code and formulas are kept |

Accepted input: `.pdf`, `.md`, `.txt`, or piped text. A PDF needs a text layer, so scanned pages do not work. Contents and index pages in a PDF are left out.

Press Q or Esc to stop. Finished passages are saved in a `.progress` file beside the output, so the same command continues where it stopped. Output to stdout cannot be continued.

## Type Thai, get English

Run the program without a file to open a message box:

```
translate-noi-na
```

```
> ระบบนี้ใช้ Redis เป็น cache ก่อนเขียนลง database

● This system uses Redis as a cache before writing to the▌

╭────────────────────────────────────────────────────────────╮
│ > พิมพ์ภาษาไทยที่นี่                                             │
╰────────────────────────────────────────────────────────────╯
  Enter translate · Ctrl+J new line · Esc stop · Ctrl+D exit
```

The English appears while it is being translated. Each message is translated on its own, and nothing is saved to disk.

| Key | Action |
|---|---|
| Enter | Translate. Messages sent during a translation wait for their turn |
| Ctrl+J, Alt+Enter, or `\` then Enter | New line |
| Up, Down | Move between lines, then through earlier messages |
| Esc | Stop the translation and keep what has arrived |
| Ctrl+C | Stop the translation, else clear the box, else exit |
| Ctrl+D or `/exit` | Exit |

The automatic second attempt described under "Check the result" is only for files. Here a cut-off or repeating translation shows a short note instead.

## Choose the terms

Technical terms, names, acronyms and code identifiers are detected and kept in English. To control the list, write it to a file, edit it, and pass it back:

```
translate-noi-na book.pdf --list-terms terms.txt
translate-noi-na book.pdf --terms terms.txt
```

Put one term per line. Add `=` to give a term a fixed Thai translation:

```
goroutine
load balancer
database=ฐานข้อมูล
```

With `--terms`, only the terms in your file are used.

## Listen with Read Noi Na

Send the translation straight to [read-noi-na](https://github.com/mossnana/read-noi-na), which reads it aloud while the rest is still being translated:

```
translate-noi-na book.pdf -o - | read-noi-na
```

To hear the English terms in the Thai voice, also write their Thai readings:

```
translate-noi-na book.pdf --readings book.dict.txt
read-noi-na book.th.txt --dict book.dict.txt
```

Readings from the built-in list come first in the file. The rest are guessed by the model, and the program prints the line where they start so you can check them.

## Check the result

Each passage is checked for missing terms, missing numbers, repeated or cut-off text and broken tables. A passage that fails or loses a term is translated a second time, and the better result is kept.

- A passage that still fails stays in English and is listed at the end.
- Smaller doubts, such as a term that was not kept, are listed under "Worth checking".

| Exit code | Meaning |
|---|---|
| 0 | Everything was translated |
| 1 | Stopped or failed |
| 2 | Finished, but some passages stayed in English |

This is a machine translation, so compare important passages with the original.

## Options

`translate-noi-na --help` lists everything. The useful extras are `--jobs` (passages translated at the same time; lower it if memory runs out), `--model` (another GGUF model that uses the same ChatML prompt format), `--plain` (simple progress lines), `--no-mascot` and `--stats`. `NO_COLOR` is respected.

## How it works

The input is split into headings, paragraphs, list items, table rows, code and formulas. Text is cut at sentence ends into passages of up to 900 characters, and a passage that appears more than once is translated once.

Each passage goes to [Typhoon Translate 1.5 4B](https://huggingface.co/typhoon-ai/typhoon-translate1.5-4b-gguf) through llama.cpp, together with the terms found in it. Several passages are translated at the same time, 8 on a GPU and 4 on a CPU by default, and the results are put back in order.

See [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md) for the model and libraries. Check the model's terms before you redistribute it.
