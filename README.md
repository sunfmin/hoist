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

`./gate.sh` is the definition of "may land": the same for a person and for factorium. How the tool is built is `agent-cli --help`.
