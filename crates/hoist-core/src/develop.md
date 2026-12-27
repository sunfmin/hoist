How hoist itself is checked, and which file of its repository does what: for an agent changing hoist, or wiring another tool's checks the way hoist's are wired. How each check runs and what it records is the checking tool's own help (`truefit --help`, `slimfit --help`, `docfit check --help`, `agent-cli --help`); this says only where hoist keeps each piece.

## What runs when

- The director coordinates work with `ringmaster`, runs `./gate.sh` once on the committed changes and pushes the default branch directly when it passes.
- The gate runs `cargo fmt --all --check`, `./verify.sh --gate` (Flux), clippy, `packaging/release.sh check` (descriptions and cross-compilation), `docfit check`, `truefit check` (stand-ins and promises), `sendoff check` (the macOS build and formula), `./slow.sh` (the model and its traces), `slimfit check` (nextest and checks on the changes since `origin/main`) and the doctests.
- After a change to what the simulation covers, run `truefit sim` by hand. Commit changes to `.truefit/sim.reached.json` and the model's `.truefit/models/apply.json`. `truefit promise` reads those records for checks named `sim` or `model apply`.
- `truefit contract --real tencentcloud` runs the same cases against the real cloud. It needs what the stand-in's `needs` names, a Tencent Cloud key in the optokens Profile `tencentcloud`; `tests/contract/real-ready` answers whether this host has it.

## The simulation and the model of `hoist apply`

Both are of one promise, made by ADRs 0002 and 0007: two applies of one region, each stopped anywhere and run again, take no step twice and lose no Postgres password.

- `models/Apply.tla` is the model: two runs, and only the calls that read or make a rule of the security group, the Postgres and its password. `models/Apply.cfg` is the configuration promised; `models/ApplyAtOnce.cfg` and `models/ApplyMadeOnce.cfg` are what is not promised, each kept as a counterexample (`.truefit/counterexamples/apply/`).
- `crates/hoist/examples/sim.rs` is the simulation: the real `hoist` binary, twice, against the stand-ins of curl and optokens, ordered by a seed. `tests/sim <seed>` builds and runs it (`[sim] run` in `truefit.toml`). Each line it prints is one state of the model, `{"step", "event", "checked", "state"}`, the invariants the simulation checked there, and its last line its `verdict`; `[model.trace]` in `truefit.toml` maps the model's variables to fields of `state`.
- `.truefit/traces/apply/accept/` holds a run the model must allow, `reject/` runs it must refuse (a step taken twice, a password written over): `truefit model` reruns them every time. To add one: `tests/sim <seed> > run.jsonl; truefit model apply --trace run.jsonl`, then put the file under `accept/` or `reject/`.
- `[[model]] covers` in `truefit.toml` ties each action of the model to the function of hoist that takes it.

## The stand-ins

hoist reaches the cloud only through `curl`, and 1Password's Postgres password only through `optokens` (ADR 0002). The tests put a stand-in of each first on `PATH`:

- `crates/hoist/examples/fake-curl.rs` answers Tencent Cloud's API and COS from a JSON file of state; `crates/hoist/examples/fake-optokens.rs` keeps Fields in one. Each one's doc comment lists the environment it reads: its state file, its log of calls, and its faults (`FAKE_CURL_FAULT`, `FAKE_OPTOKENS_FAULT`).
- The contract of fake-curl is `[[standin]] tencentcloud` in `truefit.toml`: each case is one call hoist makes, as hoist makes it, with its config on stdin. `tests/contract/tc-shape <fake-curl|real-curl> <args>…` runs one side and prints only what hoist reads of the answer, so the two sides compare. `tests/contract/fake-curl` runs the stand-in through cargo; `tests/contract/real-curl` runs the real curl, signed by `tests/contract/sign.py` with the key optokens holds; `tests/contract/real-ready` is the case's `ready`. A case with `fault` runs the stand-in under `FAKE_CURL_FAULT` set to it.
- To add a case: copy one, set the call's `args` and `stdin` as `crates/hoist-service/src/curl.rs` builds them, and, where the answer holds values that differ between the two sides, a jq filter as `env = { SHAPE = "…" }`.

## What hoist is pinned to

`Cargo.toml` pins each git dependency by `rev`: `agent-help` and `agent-cli-runtime` at one agent-cli commit, `opcore` (1Password, ADR 0003) at the one optokens and sesame use, and Flux at the one `./verify.sh` runs. A bump moves one `rev` in a commit of its own, with `Cargo.lock`.
