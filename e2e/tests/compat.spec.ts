// GitHub issue 461 — the released CLIs that the server claims to accept
// work with the server of this tree. The oldest is `MINIMUM_CLI`, the newest
// released one is `CLI_VERSION` (crates/kairos-core/src/compat.rs). Each is
// downloaded from its GitHub release, so the test needs github.com.

import { test, expect } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { mintToken } from '../helpers/auth';

const GUI = process.env.E2E_GUI_BASE_URL ?? 'http://localhost:41080';
const compat = fs.readFileSync(
  path.resolve(process.cwd(), '../crates/kairos-core/src/compat.rs'),
  'utf8',
);
const constant = (name: string): string => {
  const found = compat.match(new RegExp(`const ${name}: &str = "([^"]+)"`));
  if (!found) throw new Error(`compat.rs has no ${name}`);
  return found[1];
};
const versions = [...new Set([constant('MINIMUM_CLI'), constant('CLI_VERSION')])];

const TARGETS: Record<string, string> = {
  'darwin-arm64': 'aarch64-apple-darwin',
  'darwin-x64': 'x86_64-apple-darwin',
  'linux-x64': 'x86_64-unknown-linux-gnu',
  'linux-arm64': 'aarch64-unknown-linux-gnu',
};

/** The released CLI of `version`, in `dir`. Null when it is not released. */
async function released(version: string, dir: string): Promise<string | null> {
  const target = TARGETS[`${process.platform}-${process.arch}`];
  const file = `kairos-${version}-${target}.tar.gz`;
  for (const tag of [`cli-v${version}`, `v${version}`]) {
    const res = await fetch(
      `https://github.com/colliery-io/kairos/releases/download/${tag}/${file}`,
    );
    if (!res.ok) continue;
    fs.writeFileSync(path.join(dir, file), Buffer.from(await res.arrayBuffer()));
    execFileSync('tar', ['-xzf', file], { cwd: dir });
    return path.join(dir, 'kairos');
  }
  return null;
}

for (const version of versions) {
  test(`the released CLI ${version} works with this server`, async () => {
    test.setTimeout(120_000);
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'kairos-compat-'));
    const cli = await released(version, dir);
    // The version that a pull request is about to release has no tarball yet.
    test.skip(cli === null, `the CLI ${version} is not released`);

    const token = await mintToken();
    const res = await fetch(`${GUI}/api/me/agent-keys`, {
      method: 'POST',
      headers: { authorization: `Bearer ${token}`, 'content-type': 'application/json' },
      body: JSON.stringify({ name: `compat ${version} ${Date.now()}` }),
    });
    expect(res.status).toBe(201);
    const { key } = await res.json();
    const env = {
      PATH: process.env.PATH,
      HOME: dir,
      KAIROS_URL: GUI,
      KAIROS_KEY: key,
      KAIROS_MCP_KEY: key,
      KAIROS_UPDATE_CHECK: '0',
    };
    const run = (args: string[], input?: string) =>
      execFileSync(cli!, args, { env, input, encoding: 'utf8', timeout: 60_000 });

    expect(run(['--version'])).toContain(version);
    expect(run(['me'])).toContain('Tasks');
    expect(run(['boards', 'list'])).toContain('platform-delivery');

    // The MCP proxy of the plugin: the tools come from the server.
    const messages = [
      {
        jsonrpc: '2.0',
        id: 1,
        method: 'initialize',
        params: {
          protocolVersion: '2025-06-18',
          capabilities: {},
          clientInfo: { name: 'compat', version: '0' },
        },
      },
      { jsonrpc: '2.0', method: 'notifications/initialized' },
      { jsonrpc: '2.0', id: 2, method: 'tools/call', params: { name: 'whoami', arguments: {} } },
    ];
    const answers = run(['mcp-proxy'], messages.map((m) => JSON.stringify(m)).join('\n') + '\n');
    expect(answers).toContain('alice@kairos.test');
  });
}
