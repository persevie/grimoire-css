#!/usr/bin/env node
'use strict';
// Runs the native binary with the same arguments, stdio and exit status.
const { spawn } = require('node:child_process');
const { binaryPath } = require('./index.cjs');

let binary;
try {
  binary = binaryPath();
} catch (error) {
  console.error(error.message);
  process.exit(1);
}

const child = spawn(binary, process.argv.slice(2), { stdio: 'inherit' });
const signals = ['SIGINT', 'SIGTERM'];
// The child gets the signal; this process stays until the child exits.
const forward = (signal) => child.kill(signal);
for (const signal of signals) process.on(signal, forward);

child.on('error', (error) => {
  console.error(`@persevie/grimoire-css cannot start ${binary}: ${error.message}`);
  process.exit(1);
});
child.on('exit', (code, signal) => {
  for (const name of signals) process.off(name, forward);
  if (signal) {
    // End with the same signal, so the caller sees how the binary ended.
    process.kill(process.pid, signal);
    return;
  }
  process.exit(code);
});
