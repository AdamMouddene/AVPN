import { cpSync, rmSync } from 'node:fs';
const at = p => new URL(p, import.meta.url);
rmSync(at('public'), { recursive: true, force: true });
cpSync(at('../ui'), at('public'), { recursive: true });
