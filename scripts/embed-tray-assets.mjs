// Regenerate the packaged tray assets: node scripts/embed-tray-assets.mjs
import { readFileSync, writeFileSync } from 'node:fs';
const files = { template: 'trayTemplate.png', template2x: 'trayTemplate@2x.png', normal: 'tray.png', normal2x: 'tray@2x.png', linux: 'tray-linux.png' };
const lines = ['// Generated from apps/desktop/resources/tray by node scripts/embed-tray-assets.mjs.'];
for (const [name, file] of Object.entries(files)) lines.push(`export const ${name} = "data:image/png;base64,${readFileSync(`apps/desktop/resources/tray/${file}`).toString('base64')}";`);
writeFileSync('apps/desktop/src/tray/trayAssets.ts', lines.join('\n') + '\n');
