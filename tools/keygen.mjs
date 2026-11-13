// One-time: create the ed25519 key that signs content (delta) updates.
// Private key stays outside the repo in ~/.savedit-keys; the public key is compiled into the app.
import { generateKeyPairSync, createPublicKey } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const dir = path.join(os.homedir(), '.savedit-keys'), priv = path.join(dir, 'content.key');
fs.mkdirSync(dir, { recursive: true });
if (!fs.existsSync(priv)) {
  const { privateKey } = generateKeyPairSync('ed25519');
  fs.writeFileSync(priv, privateKey.export({ type: 'pkcs8', format: 'pem' }), { mode: 0o600 });
  console.log('created', priv);
}
const raw = Buffer.from(createPublicKey(fs.readFileSync(priv)).export({ format: 'jwk' }).x, 'base64url');
const out = path.join(import.meta.dirname, '..', 'src-tauri', 'keys', 'content.pub');
fs.mkdirSync(path.dirname(out), { recursive: true });
fs.writeFileSync(out, raw.toString('base64'));
console.log('public key ->', out);
