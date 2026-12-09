# Gate 1 benchmark protocol (pre-registration)

This protocol freezes targets before collecting results. No result in this
repository is evidence that a Gate 1 threshold has passed yet.

## Environment and repetitions

Record Codex CLI and model versions, exact prompts, available tools, repository
commit, operating system, CPU, network conditions and cache state. Run each arm
at least 20 times in randomized order: 5 cold-cache and 15 warm-cache samples.
Do not discard failures or outliers; report all samples, median, IQR, minimum
and maximum. Only infrastructure failures unrelated to all arms may be rerun,
with both attempts recorded.

Arms are Baseline A (native Codex), Baseline B (human-written equivalent script)
and System (tracejit). Include model token/latency costs of tool selection and
the final answer. System additionally includes compile/review/tuning and
maintenance amortization. Baseline B includes script implementation and
maintenance cost. Local VM time and MCP/recovery overhead are separate fields,
not substitutes for end-to-end time.

## Frozen acceptance targets

- Fast path: median end-to-end tokens at least 50% lower than Baseline A;
  median end-to-end elapsed time at least 30% lower; task success not lower.
- Recovery: for pre-registered mid/late deopts only, median end-to-end tokens
  at least 25% lower than host recovery without checkpoints. Also report the
  net result over every deopt, including low-value direct fallbacks.
- Guards: false deopts on normal variants at most 10%; no silent incorrect
  result in the registered fault set; task success not materially below A.

The three fixed case classes are a healthy Cargo workspace, a real business
failure (missing license/version/lockfile), and an unsupported late Cargo
structure. CI compliance is evaluated independently with healthy, missing
workflow, missing trigger and invalid YAML variants.

## Recovery policy and cost

Cargo checkpoint policy: at least three completed steps, at least 1 KiB read,
at least two files, a non-empty remaining goal and a 15-minute TTL. Its fixed
protocol cost is `resume + complete`. Do not force ticket use for early deopts.
For `N` executions:

`Total(N) = Compile + Review + TuneAndMaintain(N) + N * ((1-Pdeopt)*Fast + Pdeopt*Deopt)`

Report break-even against A and B independently; no specific break-even `N` is
assumed. Save raw newline-delimited JSON samples according to `schema.json`,
then run `python research/benchmarks/analyze.py samples.jsonl`.

