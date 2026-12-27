# hoist

`hoist` puts a stateless service binary into production: on a cloud's virtual machines in a scaling group, behind a load balancer, with a managed Postgres and an object storage bucket, in each region the service's hoist.toml declares. Its first reader is an AI agent. Why it is declarative, and what it does not do, is [ADR 0001](docs/adr/0001-declarative-deploys.md); its words are the [glossary](GLOSSARY.md).

## Install

```sh
brew install sunfmin/tap/hoist
```

## Use

`hoist --help` is the manual, and its only copy: it lists every command, and `hoist <command> --help` says what one reads, writes and answers. Every command answers one JSON object on stdout; `hoist doctor` says whether this machine can run it.

An agent that works with the tool is sent to its help by [the skill](skills/hoist/SKILL.md).

## Develop

`agent-cli --help` describes how to build a Rust tool. `hoist help develop` lists this repo's checks.

One director coordinates work with `ringmaster` in one directory on one branch. Use `ringmaster start` for a second agent. Once everyone has committed, the director runs `./gate.sh` once and pushes the default branch directly if it passes. Track deferred work in GitHub issues.

Release Hoist only when the owner asks. Run `sendoff plan hoist`, review the commits, version and any refusals, then run `sendoff run <plan id>`. This also updates Scoop. Resume an interrupted release with the same id ([ADR 0008](docs/adr/0008-sendoff-releases-hoist.md)).
