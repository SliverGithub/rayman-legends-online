#!/usr/bin/env node
// Compatibility launcher: the real online server is the Rust binary.
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import { resolve } from 'node:path';

const here = import.meta.dirname;
const repo = resolve(here, '..');
const bin = process.env.ONLINE_RUST_BIN || resolve(repo, 'online-rust/target/release/rayman-online-server');
if (!existsSync(bin)) {
  console.error(`missing ${bin}; run: cargo build --release --offline --manifest-path ${resolve(repo, 'online-rust/Cargo.toml')}`);
  process.exit(1);
}
const args = process.argv.slice(2);
if (!args.some((a) => a === '--data' || a.startsWith('--data='))) args.unshift('--data', resolve(here, 'data'));
const child = spawn(bin, args, { stdio: 'inherit' });
for (const sig of ['SIGINT', 'SIGTERM']) process.on(sig, () => child.kill(sig));
child.on('exit', (code, sig) => process.exit(code ?? (sig ? 0 : 1)));
