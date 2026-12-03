#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

fixture=''
case "${1:-}" in
  prepare)
    mkdir -p .lossle-local
    fixture=$(mktemp -d "$PWD/.lossle-local/workbench.XXXXXXXX")
    export LOSSLE_WORKBENCH_DIR="$fixture"
    export PHOENIX_MAINNET_BPF_PROGRAMS=1
    export PHOENIX_MAINNET_BPF_PROGRAM_CACHE_DIR="$PWD/.lossle-local/elf"
    cargo build-sbf --manifest-path programs/lossle/Cargo.toml -- --locked
    cargo test --locked -p lossle-litesvm --test native -- --ignored
    printf '\nLocal fixture: %s\n' "$fixture"
    printf 'Start it with: bash scripts/local-workbench.sh serve %q\n' "$fixture"
    ;;
  serve)
    fixture=${2:?Specify the directory printed by prepare.}
    [[ -f "$fixture/keeper.json" && -d "$fixture/accounts" ]]
    elf="$PWD/.lossle-local/elf"
    exec solana-test-validator --bind-address 127.0.0.1 --rpc-port 8899 \
      --ledger "$fixture/ledger" --account-dir "$fixture/accounts" --ticks-per-slot 512 \
      --mint 7isfNVgkf2Wz22DRuB1Yipdk7pLz3wVG8vroJCCQpVKX \
      --bpf-program EtrnLzgbS7nMMy5fbD42kXiUzGg8XQzJ972Xtk1cjWih "$elf/phoenix_eternal-mainnet.so" \
      --bpf-program RiSeVw3ZjNfsaXPRb4mgaqYaEEt41pNNJoDvVh7pgQj "$elf/phoenix_hawkeye-mainnet.so" \
      --bpf-program "$(node_modules/.bin/tsx -e 'import {LOSSLE} from "./shared/mandate"; console.log(LOSSLE.toBase58())')" "$PWD/target/deploy/lossle.so"
    ;;
  *) printf 'Usage: bash scripts/local-workbench.sh prepare | serve <fixture-dir>\n' >&2; exit 2 ;;
esac
