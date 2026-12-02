import { build } from 'esbuild';
import pkg from './package.json' with { type: 'json' };
import fs from 'node:fs';

const version = process.env.ZEN_VERSION || pkg.version;
const raw = 'https://raw.githubusercontent.com/ARTHURMURILO/janitorai-go-and-image-intake-fixer/main/browser/dist/janitorai-zen.user.js';
const banner = `// ==UserScript==
// @name         JanitorAI: Real Image Intake (bridge companion)
// @namespace    https://github.com/ARTHURMURILO/janitorai-go-and-image-intake-fixer
// @version      ${version}
// @description  Composer-first multimodal intake for JanitorAI via your own Zen bridge: attach images/audio/files, inline attachment tray, route diagnostics, native-feeling settings, model-editor route harness.
// @author       Arthur + DSH
// @license      MIT
// @homepageURL  https://github.com/ARTHURMURILO/janitorai-go-and-image-intake-fixer
// @supportURL   https://github.com/ARTHURMURILO/janitorai-go-and-image-intake-fixer/issues
// @updateURL    https://raw.githubusercontent.com/ARTHURMURILO/janitorai-go-and-image-intake-fixer/main/janitorai-image-intake.user.js
// @downloadURL  https://raw.githubusercontent.com/ARTHURMURILO/janitorai-go-and-image-intake-fixer/main/janitorai-image-intake.user.js
// @match        https://janitorai.com/*
// @match        https://*.janitorai.com/*
// @grant        GM_getValue
// @grant        GM_setValue
// @grant        GM_xmlhttpRequest
// @grant        GM_info
// @connect      *
// @run-at       document-idle
// @noframes
// ==/UserScript==
`;
const dev = process.env.ZEN_DEV === '1';
await build({
  entryPoints: ['src/main.ts'],
  bundle: true,
  format: 'iife',
  target: ['es2020'],
  outfile: 'dist/janitorai-zen.user.js',
  banner: { js: banner },
  sourcemap: dev ? 'inline' : false,
  minify: !dev,
  legalComments: 'none',
  logLevel: 'info',
});
const size = fs.statSync('dist/janitorai-zen.user.js').size;
console.log(`built dist/janitorai-zen.user.js (${(size / 1024).toFixed(1)} kB, v${version}${dev ? ', dev' : ''})`);
