# hoist

`hoist` is a command-line tool whose first reader is an AI agent. Say here, in a sentence or two, what it does and for whom.

## Install

```sh
brew install sunfmin/tap/hoist
```

## Use

`hoist --help` is the manual, and its only copy: it lists every command, and `hoist <command> --help` says what one reads, writes and answers. Every command answers one JSON object on stdout; `hoist doctor` says whether this machine can run it.

An agent that works with the tool is sent to its help by [the skill](skills/hoist/SKILL.md).

## Develop

`./gate.sh` is the definition of "may land": the same for a person and for factorium. How the tool is built is `agent-cli --help`.
