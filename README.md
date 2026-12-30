# Train Medic

Train Medic wraps a training job, watches it, and explains why it failed. It is one small Rust binary, and it needs no changes to your training code.

> **Early prototype.** It detects and explains failures today. Proposing and testing code fixes with an AI model comes next.

```bash
cargo build --release
./target/release/train-medic run -- python train.py
```

It also wraps `torchrun`, and picks out the rank that failed first:

```text
$ train-medic run -- torchrun --standalone --nproc-per-node 2 one_rank_crashes.py
...
╭─  ✚ train-medic  ───────────────────────────────────────────────────────────────────────
│
│  ✖ Cause: Two tensors have incompatible shapes.
│    exit code 1 · ran 4.2s · peak memory 1.2 GB
│
│  Evidence  rank 1: RuntimeError: mat1 and mat2 shapes cannot be multiplied (8x5 and 4x1)
│            (stderr line 17)
│  Layer     application
│  Error     rank 1: RuntimeError: mat1 and mat2 shapes cannot be multiplied (8x5 and 4x1)
│  Where     examples/broken/one_rank_crashes.py:13 in <module>
│  Try       Compare the two shapes in the message with the layer sizes at the reported
│            line.
│  Also      Another process closed its connection, usually because it had already failed.
│  Not seen  GPU hardware fault, data or storage problem, launch problem, numerical
│            instability, out of memory
│  Saved in  .train-medic/runs/1798657703438-498926
│
╰─────────────────────────────────────────────────────────────────────────────────────────
```

If you already have a log, point it at the file:

```bash
train-medic diagnose slurm-1234.out
```

## How it behaves

- **It stays out of the way.** The job writes straight to log files, and Train Medic follows them. If Train Medic is killed, the job keeps running.
- **It keeps the job's behaviour.** Exit codes pass through, and so do the signals that Slurm and Kubernetes send before stopping a job. Output goes to a file first, so programs that check for a terminal will see none.
- **It separates causes from after-effects.** A connection reset or a collective timeout is never reported as the root cause. If the log holds only after-effects, the report says so.
- **It warns about silence.** After 10 minutes without output, it says that the job may be stuck, and leaves the job running. Change this with `--stall-after`.
- **It is easy to spot.** In a terminal, its messages carry a coloured badge and the report is framed. In files and pipes they are plain text. Use `--color always` or `--color never` to choose, or set `NO_COLOR`.

Each run is saved in `.train-medic/runs/` with both logs and a `case.json`. These files can contain anything your job prints, so they are readable only by you.

Train Medic sets `PYTHONUNBUFFERED` and `PYTHONFAULTHANDLER` for the job unless you already set them, so that the last lines before a crash are kept.

## Add a failure signature

Signatures live in [`rules/builtin.toml`](rules/builtin.toml). Add an entry there, and a test: either a line in `src/rules.rs`, or a script in `examples/broken` that fails that way.

```bash
cargo test                       # fast
cargo test -- --include-ignored  # also runs the broken jobs; needs PyTorch
```

## Credits

The split between causes and after-effects, and reporting which kinds of failure were not seen, follow ideas from [DeepTrace](https://github.com/DeepLink-org/DeepTrace). No DeepTrace code is used.

## License

Apache 2.0
