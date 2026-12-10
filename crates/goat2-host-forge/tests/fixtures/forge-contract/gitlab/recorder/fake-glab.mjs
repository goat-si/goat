#!/usr/bin/env node
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import http from 'node:http';
const config = JSON.parse(readFileSync(join(dirname(fileURLToPath(import.meta.url)), 'config.json'), 'utf8'));
const args = process.argv.slice(2);
if (args[0] === '--version') console.log('glab version 9.9.9');
else if (args[0] === 'config') { /* redirect probe config */ }
else if (args[0] === 'auth') console.log(config.token);
else if (args[0] === 'api' && process.env.GITLAB_TOKEN?.startsWith('goat-probe-')) {
  const host = args[args.indexOf('--hostname') + 1];
  const method = args.includes('POST') ? 'POST' : 'GET';
  await new Promise((resolve) => {
    const req = http.request(`http://${host}/api/v4/${args[1]}`, { method, headers: { authorization: `Bearer ${process.env.GITLAB_TOKEN}` } }, res => { res.resume(); res.on('end', resolve); });
    req.on('error', () => { process.exitCode = 1; resolve(); });
    req.end(method === 'POST' ? '{}' : undefined);
  });
} else if (args[0] === 'api') {
  let input = ''; for await (const chunk of process.stdin) input += chunk;
  const method = args.includes('--method') ? args[args.indexOf('--method') + 1] : (input ? 'POST' : 'GET');
  const response = await fetch(config.endpoint, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({method, path: args[1] === 'graphql' ? '/api/graphql' : `/api/v4/${args[1]}`, ...(input ? {json: JSON.parse(input)} : {})}) });
  const data = await response.json();
  if (data.mismatch) { console.error(data.mismatch); process.exitCode = 1; }
  else if (data.status < 200 || data.status >= 300) {
    const body = data.json === undefined ? (data.body ?? '') : JSON.stringify(data.json);
    process.stdout.write(body);
    const message = data.json?.message;
    const errors = Array.isArray(data.json?.errors) ? data.json.errors.map(x => typeof x === 'string' ? x : x?.message).filter(Boolean).join('\n') : '';
    console.error(`glab: ${typeof message === 'string' && message ? `${message} (HTTP ${data.status})` : errors || `HTTP ${data.status}`}`);
    process.exitCode = 1;
  } else if (data.json !== undefined) process.stdout.write(JSON.stringify(data.json));
  else if (data.body !== undefined) process.stdout.write(data.body);
} else process.exitCode = 2;
