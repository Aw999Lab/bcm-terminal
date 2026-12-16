import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import zlib from 'node:zlib';


function readSubByteSample(rowBuf, sampleIndex, bitDepth) {
  const samplesPerByte = 8 / bitDepth;
  const byteIdx = Math.floor(sampleIndex / samplesPerByte);
  const shift = 8 - bitDepth * (1 + (sampleIndex % samplesPerByte));
  return (rowBuf[byteIdx] >> shift) & ((1 << bitDepth) - 1);
}

function extractPngPixelRgb(curr, x, { colorType, bitDepth, channels, plte }) {
  if (colorType === 3) {
    const palIdx = bitDepth === 8 ? curr[x] : readSubByteSample(curr, x, bitDepth);
    const off = palIdx * 3;
    if (!plte || off + 2 >= plte.length) return null;
    return [plte[off], plte[off + 1], plte[off + 2]];
  }
  if (colorType === 0 || colorType === 4) {
    if (bitDepth < 8) {
      const sample = readSubByteSample(curr, x * channels, bitDepth);
      const v = Math.round((sample * 255) / ((1 << bitDepth) - 1));
      return [v, v, v];
    }
    const bytesPerSample = bitDepth === 16 ? 2 : 1;
    const v = curr[x * channels * bytesPerSample];
    return [v, v, v];
  }
  const bytesPerSample = bitDepth === 16 ? 2 : 1;
  const base = x * channels * bytesPerSample;
  return [curr[base], curr[base + bytesPerSample], curr[base + 2 * bytesPerSample]];
}

const VALID_PNG_BIT_DEPTHS = {
  0: new Set([1, 2, 4, 8, 16]),
  2: new Set([8, 16]),
  3: new Set([1, 2, 4, 8]),
  4: new Set([8, 16]),
  6: new Set([8, 16]),
};

/**
 * Computes mean perceived luminance (0-255) across sampled pixels of a non-interlaced PNG,
 * decoding PLTE palettes for indexed-color (colorType === 3) images.
 */
export function computePngMeanLuminance(filePath) {
  const buf = fs.readFileSync(filePath);
  if (buf.length < 33 || buf.readUInt32BE(0) !== 0x89504e47) return null;
  let width = 0;
  let height = 0;
  let bitDepth = 8;
  let colorType = 0;
  let interlace = 0;
  let plte = null;
  const idats = [];
  let off = 8;
  while (off + 12 <= buf.length) {
    const len = buf.readUInt32BE(off);
    if (off + 12 + len > buf.length) break;
    const type = buf.toString('ascii', off + 4, off + 8);
    const data = buf.subarray(off + 8, off + 8 + len);
    if (type === 'IHDR' && data.length >= 13) {
      width = data.readUInt32BE(0);
      height = data.readUInt32BE(4);
      bitDepth = data[8];
      colorType = data[9];
      interlace = data[12];
    } else if (type === 'PLTE') {
      plte = data;
    } else if (type === 'IDAT') {
      idats.push(data);
    } else if (type === 'IEND') {
      break;
    }
    off += 12 + len;
  }
  const validDepths = VALID_PNG_BIT_DEPTHS[colorType];
  if (!width || !height || idats.length === 0 || interlace !== 0 || !validDepths?.has(bitDepth)) {
    return null;
  }
  if (colorType === 3 && (!plte || plte.length < 3 || plte.length % 3 !== 0)) {
    return null;
  }

  let raw;
  try {
    raw = zlib.inflateSync(Buffer.concat(idats));
  } catch {
    return null;
  }
  const channels = colorType === 6 ? 4 : colorType === 2 ? 3 : colorType === 4 ? 2 : 1;
  const bpp = Math.max(1, Math.ceil((channels * bitDepth) / 8));
  const stride = Math.ceil((width * channels * bitDepth) / 8);
  if (raw.length < height * (1 + stride)) return null;

  const prev = Buffer.alloc(stride);
  const curr = Buffer.alloc(stride);
  let lumSum = 0;
  let count = 0;
  const stepY = Math.max(1, Math.floor(height / 32));
  const stepX = Math.max(1, Math.floor(width / 32));
  let pos = 0;
  for (let y = 0; y < height; y++) {
    const filter = raw[pos++];
    for (let i = 0; i < stride; i++) {
      const x = raw[pos++];
      const a = i >= bpp ? curr[i - bpp] : 0;
      const b = prev[i];
      const c = i >= bpp ? prev[i - bpp] : 0;
      let v = x;
      if (filter === 1) v = (x + a) & 255;
      else if (filter === 2) v = (x + b) & 255;
      else if (filter === 3) v = (x + ((a + b) >> 1)) & 255;
      else if (filter === 4) {
        const p = a + b - c;
        const pa = Math.abs(p - a);
        const pb = Math.abs(p - b);
        const pc = Math.abs(p - c);
        const pr = pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
        v = (x + pr) & 255;
      }
      curr[i] = v;
    }
    if (y % stepY === 0) {
      for (let x = 0; x < width; x += stepX) {
        const rgb = extractPngPixelRgb(curr, x, { colorType, bitDepth, channels, plte });
        if (!rgb) return null;
        lumSum += 0.299 * rgb[0] + 0.587 * rgb[1] + 0.114 * rgb[2];
        count++;
      }
    }
    curr.copy(prev);
  }
  return count > 0 ? lumSum / count : null;
}

function listFilesRec(dir, predicate, out = []) {
  if (!fs.existsSync(dir)) return out;
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      listFilesRec(full, predicate, out);
    } else if (entry.isFile() && predicate(full, entry.name)) {
      out.push(full);
    }
  }
  return out;
}

function rel(root, absPath) {
  return path.relative(root, absPath).replace(/\\/g, '/');
}

function findLineNumber(text, index) {
  let line = 1;
  for (let i = 0; i < index; i++) {
    if (text.charCodeAt(i) === 10) line++;
  }
  return line;
}

function findMatchingForward(text, openIdx, openCh, closeCh) {
  let depth = 0;
  for (let i = openIdx; i < text.length; i++) {
    const ch = text[i];
    if (ch === openCh) depth++;
    else if (ch === closeCh) {
      depth--;
      if (depth === 0) return i;
    }
  }
  return -1;
}

function findMatchingBackward(text, closeIdx, openCh, closeCh) {
  let depth = 0;
  for (let i = closeIdx; i >= 0; i--) {
    const ch = text[i];
    if (ch === closeCh) depth++;
    else if (ch === openCh) {
      depth--;
      if (depth === 0) return i;
    }
  }
  return -1;
}

function splitTopLevelArgs(text, startIdx, endIdx) {
  const args = [];
  let parenDepth = 0;
  let braceDepth = 0;
  let bracketDepth = 0;
  let argStart = startIdx;
  for (let i = startIdx; i < endIdx; i++) {
    const ch = text[i];
    if (ch === '(') parenDepth++;
    else if (ch === ')') parenDepth = Math.max(0, parenDepth - 1);
    else if (ch === '{') braceDepth++;
    else if (ch === '}') braceDepth = Math.max(0, braceDepth - 1);
    else if (ch === '[') bracketDepth++;
    else if (ch === ']') bracketDepth = Math.max(0, bracketDepth - 1);
    else if (ch === ',' && parenDepth === 0 && braceDepth === 0 && bracketDepth === 0) {
      args.push({ start: argStart, end: i });
      argStart = i + 1;
    }
  }
  if (argStart < endIdx && text.slice(argStart, endIdx).trim() !== '') {
    args.push({ start: argStart, end: endIdx });
  }
  return args;
}

function findTryBlockBeforeCatch(masked, catchIdx) {
  let p = catchIdx - 1;
  while (p >= 0 && /\s/.test(masked[p])) p--;
  if (p < 0 || masked[p] !== '}') return null;
  const openBrace = findMatchingBackward(masked, p, '{', '}');
  if (openBrace < 0) return null;
  let k = openBrace - 1;
  while (k >= 0 && /\s/.test(masked[k])) k--;
  if (k >= 2 && masked.slice(k - 2, k + 1) === 'try') {
    const beforeTry = k - 3 >= 0 ? masked[k - 3] : '';
    if (!/[A-Za-z0-9_$]/.test(beforeTry)) {
      return masked.slice(openBrace, p + 1);
    }
  }
  return null;
}

const JS_CHAIN_STOP_KEYWORDS = new Set([
  'return',
  'void',
  'await',
  'throw',
  'yield',
  'typeof',
  'new',
  'else',
  'do',
  'case',
  'in',
  'of',
]);

function extractMemberChainBefore(masked, dotIdx) {
  let p = dotIdx - 1;
  while (p >= 0) {
    while (p >= 0 && /\s/.test(masked[p])) p--;
    if (p < 0) break;
    const ch = masked[p];
    if (ch === ')') {
      const open = findMatchingBackward(masked, p, '(', ')');
      if (open < 0) break;
      p = open - 1;
      continue;
    }
    if (ch === ']') {
      const open = findMatchingBackward(masked, p, '[', ']');
      if (open < 0) break;
      p = open - 1;
      continue;
    }
    if (ch === '>' && (p === 0 || masked[p - 1] !== '=')) {
      const open = findMatchingBackward(masked, p, '<', '>');
      if (open < 0) break;
      p = open - 1;
      continue;
    }
    if (ch === '.') {
      p--;
      let q = p;
      while (q >= 0 && /\s/.test(masked[q])) q--;
      if (q >= 0 && masked[q] === '?') {
        p = q - 1;
      }
      continue;
    }
    if (/[A-Za-z0-9_$]/.test(ch)) {
      const endWord = p + 1;
      while (p >= 0 && /[A-Za-z0-9_$]/.test(masked[p])) p--;
      const word = masked.slice(p + 1, endWord);
      if (JS_CHAIN_STOP_KEYWORDS.has(word)) {
        return masked.slice(endWord, dotIdx);
      }
      continue;
    }
    break;
  }
  return masked.slice(Math.max(0, p + 1), dotIdx);
}

function maskJsCommentsAndStringsPreservingLength(src, { keepStrings = false } = {}) {
  const out = [];
  const n = src.length;
  let i = 0;
  let prevSig = '';
  const templateBraceStack = [];
  const pushStrChar = (c) => (keepStrings ? c : c === '\n' ? '\n' : ' ');
  const canStartRegex = () =>
    prevSig === '' ||
    '([{,;:=?!~&|^+-*%'.includes(prevSig) ||
    prevSig === 'return' ||
    prevSig === 'throw' ||
    prevSig === 'case' ||
    prevSig === 'else' ||
    prevSig === 'typeof' ||
    prevSig === 'void' ||
    prevSig === 'await' ||
    prevSig === 'in' ||
    prevSig === 'of';

  while (i < n) {
    const ch = src[i];
    const next = src[i + 1];
    if (ch === '/' && next === '/') {
      while (i < n && src[i] !== '\n') {
        out.push(' ');
        i++;
      }
      continue;
    }
    if (ch === '/' && next === '*') {
      out.push(' ', ' ');
      i += 2;
      while (i < n) {
        if (src[i] === '*' && src[i + 1] === '/') {
          out.push(' ', ' ');
          i += 2;
          break;
        }
        out.push(src[i] === '\n' ? '\n' : ' ');
        i++;
      }
      continue;
    }
    if (ch === "'" || ch === '"') {
      const quote = ch;
      out.push(keepStrings ? quote : ' ');
      i++;
      while (i < n) {
        if (src[i] === '\\' && i + 1 < n) {
          out.push(keepStrings ? '\\' : ' ', pushStrChar(src[i + 1]));
          i += 2;
          continue;
        }
        if (src[i] === quote) {
          out.push(keepStrings ? quote : ' ');
          i++;
          break;
        }
        out.push(pushStrChar(src[i]));
        i++;
      }
      prevSig = quote;
      continue;
    }
    if (ch === '`') {
      out.push(keepStrings ? '`' : ' ');
      i++;
      while (i < n) {
        if (src[i] === '\\' && i + 1 < n) {
          out.push(keepStrings ? '\\' : ' ', pushStrChar(src[i + 1]));
          i += 2;
          continue;
        }
        if (src[i] === '$' && src[i + 1] === '{') {
          out.push(keepStrings ? '$' : ' ', keepStrings ? '{' : ' ');
          i += 2;
          templateBraceStack.push(1);
          prevSig = '{';
          break;
        }
        if (src[i] === '`') {
          out.push(keepStrings ? '`' : ' ');
          i++;
          prevSig = '`';
          break;
        }
        out.push(pushStrChar(src[i]));
        i++;
      }
      continue;
    }
    if (ch === '/' && canStartRegex()) {
      out.push(keepStrings ? '/' : ' ');
      i++;
      let inClass = false;
      while (i < n) {
        if (src[i] === '\\' && i + 1 < n) {
          out.push(keepStrings ? '\\' : ' ', pushStrChar(src[i + 1]));
          i += 2;
          continue;
        }
        if (src[i] === '[') inClass = true;
        else if (src[i] === ']') inClass = false;
        else if (src[i] === '/' && !inClass) {
          out.push(keepStrings ? '/' : ' ');
          i++;
          break;
        } else if (src[i] === '\n') {
          break;
        }
        out.push(pushStrChar(src[i]));
        i++;
      }
      prevSig = ')';
      continue;
    }
    if (templateBraceStack.length > 0) {
      if (ch === '{') {
        templateBraceStack[templateBraceStack.length - 1]++;
      } else if (ch === '}') {
        templateBraceStack[templateBraceStack.length - 1]--;
        if (templateBraceStack[templateBraceStack.length - 1] === 0) {
          templateBraceStack.pop();
          out.push(keepStrings ? '}' : ' ');
          i++;
          while (i < n) {
            if (src[i] === '\\' && i + 1 < n) {
              out.push(keepStrings ? '\\' : ' ', pushStrChar(src[i + 1]));
              i += 2;
              continue;
            }
            if (src[i] === '$' && src[i + 1] === '{') {
              out.push(keepStrings ? '$' : ' ', keepStrings ? '{' : ' ');
              i += 2;
              templateBraceStack.push(1);
              prevSig = '{';
              break;
            }
            if (src[i] === '`') {
              out.push(keepStrings ? '`' : ' ');
              i++;
              prevSig = '`';
              break;
            }
            out.push(pushStrChar(src[i]));
            i++;
          }
          continue;
        }
      }
    }
    if (/[A-Za-z0-9_$]/.test(ch)) {
      let j = i;
      while (j < n && /[A-Za-z0-9_$]/.test(src[j])) {
        out.push(src[j]);
        j++;
      }
      prevSig = src.slice(i, j);
      i = j;
      continue;
    }
    if (!/\s/.test(ch)) {
      prevSig = ch;
    }
    out.push(ch);
    i++;
  }
  return out.join('');
}

/**
 * Replaces Rust comments, string/raw-string literals, and char literals with spaces (preserving
 * newlines and exact character offsets) while leaving lifetimes like `'_` and `'static` intact.
 */
function stripCommentsAndStringsPreservingLines(src) {
  let out = '';
  let i = 0;
  const n = src.length;
  while (i < n) {
    const ch = src[i];
    const next = src[i + 1];
    if (ch === '/' && next === '/') {
      while (i < n && src[i] !== '\n') {
        out += ' ';
        i++;
      }
      continue;
    }
    if (ch === '/' && next === '*') {
      out += '  ';
      i += 2;
      let depth = 1;
      while (i < n && depth > 0) {
        if (src[i] === '/' && src[i + 1] === '*') {
          depth++;
          out += '  ';
          i += 2;
        } else if (src[i] === '*' && src[i + 1] === '/') {
          depth--;
          out += '  ';
          i += 2;
        } else {
          out += src[i] === '\n' ? '\n' : ' ';
          i++;
        }
      }
      continue;
    }
    // Raw strings: r"...", r#"..."#, br#"..."#, cr#"..."#
    const prev = i > 0 ? src[i - 1] : '';
    const isIdentBoundary = !/[A-Za-z0-9_]/.test(prev);
    let rawPrefixLen = 0;
    if (isIdentBoundary && ch === 'r') {
      rawPrefixLen = 1;
    } else if (isIdentBoundary && (ch === 'b' || ch === 'c') && next === 'r') {
      rawPrefixLen = 2;
    }
    if (rawPrefixLen > 0) {
      let hashes = 0;
      let j = i + rawPrefixLen;
      while (j < n && src[j] === '#') {
        hashes++;
        j++;
      }
      if (j < n && src[j] === '"') {
        out += ' '.repeat(rawPrefixLen + hashes + 1);
        i = j + 1;
        while (i < n) {
          if (src[i] === '"') {
            let matchHashes = 0;
            while (matchHashes < hashes && src[i + 1 + matchHashes] === '#') {
              matchHashes++;
            }
            if (matchHashes === hashes) {
              out += ' '.repeat(1 + hashes);
              i += 1 + hashes;
              break;
            }
          }
          out += src[i] === '\n' ? '\n' : ' ';
          i++;
        }
        continue;
      }
    }
    if (ch === '"') {
      out += ' ';
      i++;
      while (i < n && src[i] !== '"') {
        if (src[i] === '\\' && i + 1 < n) {
          out += src[i + 1] === '\n' ? '\n' : '  ';
          i += 2;
          continue;
        }
        out += src[i] === '\n' ? '\n' : ' ';
        i++;
      }
      if (i < n) {
        out += ' ';
        i++;
      }
      continue;
    }
    if (ch === "'") {
      // Only treat single quotes as char literals (never lifetimes like `'_`, `'a`, `'static`).
      if (next === '\\') {
        const rest = src.slice(i, i + 16);
        const escMatch = /^'\\(?:[nrt0\\'"]|x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]{1,6}\})'/.exec(rest);
        if (escMatch) {
          out += ' '.repeat(escMatch[0].length);
          i += escMatch[0].length;
          continue;
        }
      } else if (i + 2 < n && next !== "'" && next !== '\\' && next !== '\r' && next !== '\n' && src[i + 2] === "'") {
        out += '   ';
        i += 3;
        continue;
      }
      out += ch;
      i++;
      continue;
    }
    out += ch;
    i++;
  }
  return out;
}

function extractBalancedBraceBlock(text, startIdx) {
  let depth = 0;
  let started = false;
  for (let i = startIdx; i < text.length; i++) {
    const ch = text[i];
    if (ch === '{') {
      depth++;
      started = true;
    } else if (ch === '}') {
      depth--;
      if (started && depth === 0) {
        return { start: startIdx, end: i + 1, slice: text.slice(startIdx, i + 1) };
      }
    }
  }
  return { start: startIdx, end: text.length, slice: text.slice(startIdx) };
}

function maskPreservingNewlines(text, start, end) {
  let masked = '';
  for (let i = start; i < end; i++) {
    masked += text[i] === '\n' ? '\n' : ' ';
  }
  return text.slice(0, start) + masked + text.slice(end);
}

/**
 * Replaces `#[cfg(test)]` annotated items (functions, modules, impls) with spaces while keeping
 * line numbers and character offsets exact, and leaving surrounding production items intact.
 */
function maskRustCfgTestItems(cleanRs) {
  let out = cleanRs;
  const cfgTestRe = /#\s*\[\s*cfg\s*\(\s*test\s*\)\s*\]/g;
  let m;
  while ((m = cfgTestRe.exec(out)) !== null) {
    let i = m.index + m[0].length;
    while (i < out.length) {
      while (i < out.length && /\s/.test(out[i])) i++;
      if (out[i] === '#' && out[i + 1] === '[') {
        const closeAttr = findMatchingForward(out, i + 1, '[', ']');
        if (closeAttr < 0) break;
        i = closeAttr + 1;
        continue;
      }
      break;
    }
    let paren = 0;
    let bracket = 0;
    let endIdx = -1;
    for (let j = i; j < out.length; j++) {
      const ch = out[j];
      if (ch === '(') paren++;
      else if (ch === ')') paren = Math.max(0, paren - 1);
      else if (ch === '[') bracket++;
      else if (ch === ']') bracket = Math.max(0, bracket - 1);
      else if (ch === ';' && paren === 0 && bracket === 0) {
        endIdx = j + 1;
        break;
      } else if (ch === '{' && paren === 0 && bracket === 0) {
        const closeBrace = findMatchingForward(out, j, '{', '}');
        endIdx = closeBrace >= 0 ? closeBrace + 1 : out.length;
        break;
      }
    }
    if (endIdx > m.index) {
      out = maskPreservingNewlines(out, m.index, endIdx);
      cfgTestRe.lastIndex = endIdx;
    }
  }
  return out;
}

function findRustAsyncRanges(blockText) {
  const ranges = [];
  const asyncSpawnRe = /\b(?:tauri::async_runtime::spawn|Handle::current\(\)\.spawn)\s*\(/g;
  let m;
  while ((m = asyncSpawnRe.exec(blockText)) !== null) {
    const openParen = blockText.indexOf('(', m.index);
    const closeParen = findMatchingForward(blockText, openParen, '(', ')');
    if (closeParen > openParen) {
      ranges.push([openParen, closeParen + 1]);
    }
  }
  const asyncBlockRe = /\basync(?:\s+move)?\s*\{/g;
  while ((m = asyncBlockRe.exec(blockText)) !== null) {
    const openBrace = blockText.indexOf('{', m.index);
    const closeBrace = findMatchingForward(blockText, openBrace, '{', '}');
    if (closeBrace > openBrace) {
      ranges.push([openBrace, closeBrace + 1]);
    }
  }
  return ranges;
}

function isInAnyRange(idx, ranges) {
  for (const [s, e] of ranges) {
    if (idx >= s && idx < e) return true;
  }
  return false;
}

function skipBalancedGenerics(text, ltIdx) {
  let depth = 1;
  let i = ltIdx + 1;
  while (i < text.length && depth > 0) {
    const ch = text[i];
    if (ch === '<') depth++;
    else if (ch === '>' && text[i - 1] !== '-') depth--;
    i++;
  }
  return depth === 0 ? i : -1;
}

/**
 * Returns the character offset in `fnBody` (relative to `fnBody` start) after a top-level
 * `let <named_ident> = ...inner().enter();` guard, or Infinity if none exists at brace depth 1.
 * Bare `let _ = ...` drops the guard immediately and does NOT keep the reactor entered.
 */
function findTopLevelEnterGuardOffset(fnBody) {
  let depth = 0;
  let stmtStart = 0;
  for (let i = 0; i < fnBody.length; i++) {
    const ch = fnBody[i];
    if (ch === '{') {
      depth++;
      if (depth === 1) stmtStart = i + 1;
    } else if (ch === '}') {
      depth = Math.max(0, depth - 1);
      if (depth === 1) stmtStart = i + 1;
    } else if (ch === ';' && depth === 1) {
      const stmt = fnBody.slice(stmtStart, i + 1);
      if (/\blet\s+(?:_[A-Za-z0-9_]+|[A-Za-z][A-Za-z0-9_]*)\s*=\s*[^;]*\.inner\s*\(\s*\)\s*\.enter\s*\(\s*\)/.test(stmt)) {
        return i + 1;
      }
      stmtStart = i + 1;
    }
  }
  return Infinity;
}

const RUST_IGNORED_CALLS = new Set([
  'setup', 'unwrap', 'unwrap_or_else', 'expect', 'clone', 'map', 'unwrap_or', 'join',
  'is_some', 'is_none', 'is_ok', 'is_err', 'ok', 'err', 'path', 'app_data_dir', 'manage',
  'handle', 'get_webview_window', 'set_title', 'set_skip_taskbar', 'set_always_on_bottom',
  'open_at', 'new_in_memory', 'set_runtime_profile', 'get_settings_sync',
  'set_futures_app_handle', 'spawn', 'subscribe', 'elapsed', 'interval',
  'set_missed_tick_behavior', 'tick', 'cancelled', 'wal_checkpoint_truncate', 'read',
  'write', 'lock', 'push', 'contains', 'cloned', 'iter', 'filter_map', 'collect',
  'emit', 'Ok', 'Err', 'Some', 'None', 'into', 'from', 'default', 'new', 'to_string',
  'as_str', 'trim', 'split', 'format', 'starts_with', 'ends_with', 'len', 'is_empty',
  'get', 'insert', 'remove', 'current', 'var', 'other', 'child_token', 'blocking_lock',
  'into_inner', 'fetch_add', 'load', 'store', 'send', 'send_modify', 'drop', 'channel',
  'max', 'min', 'clamp', 'is_cancelled', 'as_ref', 'as_deref', 'take',
]);

function extractRustCallsInBlock(blockText, asyncRanges) {
  const calls = [];
  const callRe = /((?:[A-Za-z_][A-Za-z0-9_]*\s*::\s*)*)([a-z_][a-z0-9_]*)\s*(?:::\s*<|\()/g;
  let cm;
  while ((cm = callRe.exec(blockText)) !== null) {
    if (isInAnyRange(cm.index, asyncRanges)) continue;
    const tail = cm[0];
    if (tail.endsWith('<')) {
      const afterGenerics = skipBalancedGenerics(blockText, cm.index + tail.length - 1);
      if (afterGenerics < 0) continue;
      let p = afterGenerics;
      while (p < blockText.length && /\s/.test(blockText[p])) p++;
      if (blockText[p] !== '(') continue;
    }
    const qualifier = (cm[1] || '').replace(/\s+/g, '');
    const fnName = cm[2];
    if (RUST_IGNORED_CALLS.has(fnName)) continue;
    if (/^(?:std|core|alloc|tokio|tauri|tracing|serde_json|Arc|Vec|String|Result|Option|Duration|SystemTime|UNIX_EPOCH|Ordering)::/i.test(qualifier)) {
      continue;
    }
    const cratePrefix = qualifier.split('::')[0] || '';
    calls.push({ fnName, cratePrefix: cratePrefix.replace(/_/g, '-'), offset: cm.index });
  }
  return calls;
}

function parseRustFnDefinitions(cratesDir) {
  const byName = new Map();
  if (!fs.existsSync(cratesDir)) return byName;
  for (const entry of fs.readdirSync(cratesDir, { withFileTypes: true })) {
    if (!entry.isDirectory()) continue;
    const crateName = entry.name;
    const crateSrc = path.join(cratesDir, crateName, 'src');
    for (const rsFile of listFilesRec(crateSrc, (_f, n) => n.endsWith('.rs'))) {
      const rawRs = fs.readFileSync(rsFile, 'utf8');
      const cleanRs = stripCommentsAndStringsPreservingLines(rawRs);
      const prodRs = maskRustCfgTestItems(cleanRs);
      const fnDefRe = /\bfn\s+([A-Za-z_][A-Za-z0-9_]*)\b/g;
      let fm;
      while ((fm = fnDefRe.exec(prodRs)) !== null) {
        const fnName = fm[1];
        const prevLineBound = Math.max(
          prodRs.lastIndexOf(';', fm.index),
          prodRs.lastIndexOf('}', fm.index),
          prodRs.lastIndexOf('{', fm.index),
        );
        const headerPrefix = prodRs.slice(prevLineBound + 1, fm.index);
        const isAsync = /(?:^|[^\w])async(?:\s+unsafe)?\s*$/.test(headerPrefix);

        let pos = fm.index + fm[0].length;
        while (pos < prodRs.length && /\s/.test(prodRs[pos])) pos++;
        if (prodRs[pos] === '<') {
          const afterGenerics = skipBalancedGenerics(prodRs, pos);
          if (afterGenerics < 0) continue;
          pos = afterGenerics;
          while (pos < prodRs.length && /\s/.test(prodRs[pos])) pos++;
        }
        if (prodRs[pos] !== '(') continue;
        const closeParen = findMatchingForward(prodRs, pos, '(', ')');
        if (closeParen < 0) continue;

        let pDepth = 0;
        let bDepth = 0;
        let bodyOpen = -1;
        let isDeclOnly = false;
        for (let k = closeParen + 1; k < prodRs.length; k++) {
          const ch = prodRs[k];
          if (ch === '(') pDepth++;
          else if (ch === ')') pDepth = Math.max(0, pDepth - 1);
          else if (ch === '[') bDepth++;
          else if (ch === ']') bDepth = Math.max(0, bDepth - 1);
          else if (ch === ';' && pDepth === 0 && bDepth === 0) {
            isDeclOnly = true;
            break;
          } else if (ch === '{' && pDepth === 0 && bDepth === 0) {
            bodyOpen = k;
            break;
          }
        }
        if (isDeclOnly || bodyOpen < 0) continue;

        const fnBlock = extractBalancedBraceBlock(prodRs, bodyOpen);
        const def = {
          id: `${rsFile}:${bodyOpen}`,
          crateName,
          rsFile,
          rawRs,
          fnName,
          isAsync,
          bodyStart: bodyOpen,
          bodySlice: fnBlock.slice,
        };
        if (!byName.has(fnName)) byName.set(fnName, []);
        byName.get(fnName).push(def);
      }
    }
  }
  return byName;
}

function scanJsxInputTags(text) {
  const tags = [];
  const re = /<input(?=[\s/>])/g;
  let m;
  while ((m = re.exec(text)) !== null) {
    let i = m.index + 6;
    let brace = 0;
    let quote = null;
    while (i < text.length) {
      const ch = text[i];
      if (quote) {
        if (ch === '\\' && i + 1 < text.length) {
          i += 2;
          continue;
        }
        if (ch === quote) quote = null;
        i++;
        continue;
      }
      if (ch === '/' && text[i + 1] === '/') {
        while (i < text.length && text[i] !== '\n') i++;
        continue;
      }
      if (ch === '/' && text[i + 1] === '*') {
        i += 2;
        while (i < text.length && !(text[i] === '*' && text[i + 1] === '/')) i++;
        i += 2;
        continue;
      }
      if (ch === "'" || ch === '"' || ch === '`') {
        quote = ch;
        i++;
        continue;
      }
      if (ch === '{') brace++;
      else if (ch === '}') brace = Math.max(0, brace - 1);
      else if (ch === '>' && brace === 0) {
        tags.push({ index: m.index, tag: text.slice(m.index, i + 1) });
        break;
      }
      i++;
    }
  }
  return tags;
}

function isSilentCatchBody(bodyMasked) {
  const trimmed = bodyMasked.trim();
  return (
    trimmed === '' ||
    /^return(?:\s+(?:null|undefined|false|\[\]|void\s+0))?\s*;?$/.test(trimmed)
  );
}

function isSilentErrorHandler(argMasked) {
  const trimmed = argMasked.trim();
  return (
    /^(?:async\s+)?(?:\([^)]*\)|[A-Za-z_$][\w$]*)?\s*=>\s*(?:\{\s*(?:return(?:\s+(?:null|undefined|false|\[\]|void\s+0))?\s*;?)?\s*\}|undefined|null|false|\[\]|void\s+0)$/.test(
      trimmed,
    ) ||
    /^(?:async\s+)?function\s*(?:[A-Za-z_$][\w$]*)?\s*\([^)]*\)\s*\{\s*(?:return(?:\s+(?:null|undefined|false|\[\]|void\s+0))?\s*;?)?\s*\}$/.test(
      trimmed,
    )
  );
}

/**
 * Runs 10 zero-token static invariants across a repo root.
 * Returns an array of `{ rule, file, line, message }` violations.
 */
export function collectInvariantViolations(repoRoot) {
  const violations = [];

  // 1. Zero `bigint` in ts-rs generated bindings
  const cratesDir = path.join(repoRoot, 'src-tauri', 'crates');
  if (fs.existsSync(cratesDir)) {
    for (const entry of fs.readdirSync(cratesDir, { withFileTypes: true })) {
      if (!entry.isDirectory()) continue;
      const bindingsDir = path.join(cratesDir, entry.name, 'bindings');
      for (const file of listFilesRec(bindingsDir, (_f, n) => n.endsWith('.ts'))) {
        const text = fs.readFileSync(file, 'utf8');
        const re = /\bbigint\b/g;
        let m;
        while ((m = re.exec(text)) !== null) {
          violations.push({
            rule: 'no-bigint-ts-bindings',
            file: rel(repoRoot, file),
            line: findLineNumber(text, m.index),
            message: 'ts-rs binding exports `bigint`; add #[ts(type = "number")] on the Rust field.',
          });
        }
      }
    }
  }

  // 2. No bare `tokio::spawn` inside Tauri `.setup(...)` or multi-hop cross-crate sync helpers called by `.setup(...)`
  const appSrcDir = path.join(cratesDir, 'bcm-app', 'src');
  if (fs.existsSync(appSrcDir)) {
    const fnIndex = parseRustFnDefinitions(cratesDir);
    const seenViolations = new Set();
    const recordSetupSpawnViolation = (rsFile, rawRs, absOffset, message) => {
      const key = `${rsFile}:${absOffset}`;
      if (seenViolations.has(key)) return;
      seenViolations.add(key);
      violations.push({
        rule: 'no-bare-tokio-spawn-in-setup',
        file: rel(repoRoot, rsFile),
        line: findLineNumber(rawRs, absOffset),
        message,
      });
    };

    const queue = [];
    const visited = new Set();
    const enqueueCall = (fnName, cratePrefix, entered, depth) => {
      const candidates = fnIndex.get(fnName) || [];
      const filtered =
        cratePrefix && candidates.some((d) => d.crateName === cratePrefix)
          ? candidates.filter((d) => d.crateName === cratePrefix)
          : candidates;
      for (const def of filtered) {
        if (def.isAsync) continue;
        const visitKey = `${def.id}:${entered ? 1 : 0}`;
        if (visited.has(visitKey)) continue;
        visited.add(visitKey);
        queue.push({ def, entered, depth });
      }
    };

    for (const appFile of listFilesRec(appSrcDir, (_f, n) => n.endsWith('.rs'))) {
      const rawApp = fs.readFileSync(appFile, 'utf8');
      const prodApp = maskRustCfgTestItems(stripCommentsAndStringsPreservingLines(rawApp));
      const setupRe = /\.setup\s*\(/g;
      let sm;
      while ((sm = setupRe.exec(prodApp)) !== null) {
        const openParen = prodApp.indexOf('(', sm.index);
        const closeParen = findMatchingForward(prodApp, openParen, '(', ')');
        if (closeParen < 0) continue;
        const setupArg = prodApp.slice(openParen + 1, closeParen);
        if (setupArg.includes('{')) {
          const asyncRanges = findRustAsyncRanges(setupArg);
          const spawnRe = /\btokio::(?:task::)?spawn(?:_blocking)?\s*\(/g;
          let spm;
          while ((spm = spawnRe.exec(setupArg)) !== null) {
            if (isInAnyRange(spm.index, asyncRanges)) continue;
            recordSetupSpawnViolation(
              appFile,
              rawApp,
              openParen + 1 + spm.index,
              'Bare `tokio::spawn(` / `tokio::task::spawn(` / `tokio::spawn_blocking(` inside `.setup(...)` panics without a reactor; use `tauri::async_runtime::spawn` or `spawn_blocking`.',
            );
          }
          for (const call of extractRustCallsInBlock(setupArg, asyncRanges)) {
            enqueueCall(call.fnName, call.cratePrefix, false, 1);
          }
        } else {
          const fnRefMatch = setupArg.trim().match(/(?:[A-Za-z_][A-Za-z0-9_]*::)*([a-z_][a-z0-9_]*)$/);
          if (fnRefMatch) {
            const parts = setupArg.trim().split('::');
            const cratePrefix = parts.length > 1 ? parts[0].replace(/_/g, '-') : '';
            enqueueCall(fnRefMatch[1], cratePrefix, false, 1);
          }
        }
      }
    }

    while (queue.length > 0) {
      const { def, entered, depth } = queue.shift();
      if (depth > 10) continue;
      const asyncRanges = findRustAsyncRanges(def.bodySlice);
      const enterGuardOffset = entered ? 0 : findTopLevelEnterGuardOffset(def.bodySlice);

      const spawnRe = /\btokio::(?:task::)?spawn(?:_blocking)?\s*\(/g;
      let spm;
      while ((spm = spawnRe.exec(def.bodySlice)) !== null) {
        if (isInAnyRange(spm.index, asyncRanges)) continue;
        if (entered || spm.index >= enterGuardOffset) continue;
        recordSetupSpawnViolation(
          def.rsFile,
          def.rawRs,
          def.bodyStart + spm.index,
          `Sync helper \`${def.fnName}\` reachable from \`.setup(...)\` invokes bare \`tokio::spawn\`/\`spawn_blocking\` before entering Tauri's async runtime.`,
        );
      }

      for (const call of extractRustCallsInBlock(def.bodySlice, asyncRanges)) {
        const calleeEntered = entered || call.offset >= enterGuardOffset;
        enqueueCall(call.fnName, call.cratePrefix, calleeEntered, depth + 1);
      }
    }
  }

  // 3. Persistent Config/Settings/Portfolio/Snapshot/Nested-Record/Deserialize-State structs require #[serde(default)]
  const persistedCrateTargets = [
    { crateName: 'bcm-strategy', nestedRe: /^(?:AutoPosition|PaperMemePosition|ClosedMemeTrade|SimulatedTrade)$/ },
    { crateName: 'bcm-core', nestedRe: /^(?:TraderPosition)$/ },
    { crateName: 'bcm-anomaly', nestedRe: /^(?:PriceAlertRule)$/ },
    { crateName: 'bcm-binance', nestedRe: /^(?:TraderFullSnapshot)$/ },
    { crateName: 'bcm-storage', nestedRe: null },
  ];
  for (const { crateName, nestedRe } of persistedCrateTargets) {
    const crateSrcDir = path.join(cratesDir, crateName, 'src');
    for (const file of listFilesRec(crateSrcDir, (_f, n) => n.endsWith('.rs'))) {
      const raw = fs.readFileSync(file, 'utf8');
      const clean = maskRustCfgTestItems(stripCommentsAndStringsPreservingLines(raw));
      const lines = clean.split(/\r?\n/);
      for (let i = 0; i < lines.length; i++) {
        const structMatch = lines[i].match(
          /^\s*(?:pub(?:\s*\([^)]*\))?\s+)?struct\s+([A-Za-z_][A-Za-z0-9_]*)\b/,
        );
        if (!structMatch) continue;
        const structName = structMatch[1];
        let k = i - 1;
        const attrLines = [];
        let bracketDepth = 0;
        while (k >= 0) {
          const line = lines[k];
          const trimmed = line.trim();
          if (!trimmed) {
            k--;
            continue;
          }
          if (bracketDepth > 0) {
            attrLines.unshift(line);
            for (let c = line.length - 1; c >= 0; c--) {
              if (line[c] === ']') bracketDepth++;
              else if (line[c] === '[') bracketDepth = Math.max(0, bracketDepth - 1);
            }
            k--;
            continue;
          }
          if (trimmed.startsWith('#') || trimmed.endsWith(']')) {
            attrLines.unshift(line);
            for (let c = line.length - 1; c >= 0; c--) {
              if (line[c] === ']') bracketDepth++;
              else if (line[c] === '[') bracketDepth = Math.max(0, bracketDepth - 1);
            }
            k--;
            continue;
          }
          break;
        }
        const header = attrLines.join('\n');
        const derivesSerde = /\b(?:Serialize|Deserialize)\b/.test(header);
        const derivesDeserialize = /\bDeserialize\b/.test(header);
        const isConfigLike =
          derivesSerde &&
          (/(?:Config|Settings|Portfolio)$/.test(structName) ||
            (crateName === 'bcm-strategy' && /Snapshot$/.test(structName)));
        const isNestedPersisted =
          derivesDeserialize && Boolean(nestedRe && nestedRe.test(structName));
        const isDeserializedState = derivesDeserialize && /State$/.test(structName);
        if (!isConfigLike && !isNestedPersisted && !isDeserializedState) continue;
        if (!/#\s*\[\s*serde\([^\]]*\bdefault\b/.test(header)) {
          violations.push({
            rule: 'strategy-config-serde-default',
            file: rel(repoRoot, file),
            line: i + 1,
            message: `Persistent struct must declare #[serde(default)] for backward-compatible SQLite deserialization: ${lines[i].trim()}`,
          });
        }
      }
    }
  }

  // 4. All numeric `<input>` (`type="number"` or `inputMode="decimal"|"numeric"`) in src/**/*.tsx (excluding tests) must have aria-label, aria-labelledby, or id
  const srcDir = path.join(repoRoot, 'src');
  for (const file of listFilesRec(srcDir, (_f, n) => n.endsWith('.tsx') && !/\.(test|spec)\.tsx$/.test(n))) {
    const raw = fs.readFileSync(file, 'utf8');
    const text = maskJsCommentsAndStringsPreservingLength(raw, { keepStrings: true });
    for (const { index, tag } of scanJsxInputTags(text)) {
      const hasNumberType = /(?<![-\w])type\s*=\s*(?:["']number["']|\{\s*["']number["']\s*\})/.test(tag);
      const hasNumericInputMode =
        /(?<![-\w])inputMode\s*=\s*(?:["'](?:decimal|numeric)["']|\{[^}]*["'](?:decimal|numeric)["'][^}]*\})/i.test(
          tag,
        );
      if (hasNumberType || hasNumericInputMode) {
        const hasLabel = /(?<![-\w])(?:aria-label|aria-labelledby|id)\s*=/.test(tag);
        if (!hasLabel) {
          violations.push({
            rule: 'labelled-number-inputs',
            file: rel(repoRoot, file),
            line: findLineNumber(raw, index),
            message:
              '<input type="number" | inputMode="decimal|numeric"> in src/**/*.tsx must define aria-label, aria-labelledby, or id.',
          });
        }
      }
    }
  }

  // 5. Multi-step userEvent tests (>= 3 userEvent. calls or >= 12 user.* calls) in src/**/*.test.tsx need explicit timeout
  const testDeclRe =
    /\b(?:it|test)(?:\s*\.\s*(?:only|skip|concurrent|sequential|todo|fails))*(?:\s*\.\s*each\b|\s*\()/g;
  for (const testFile of listFilesRec(srcDir, (_f, n) => n.endsWith('.test.tsx'))) {
    const rawTest = fs.readFileSync(testFile, 'utf8');
    const maskedTest = maskJsCommentsAndStringsPreservingLength(rawTest);
    let tm;
    testDeclRe.lastIndex = 0;
    while ((tm = testDeclRe.exec(maskedTest)) !== null) {
      let openParen = -1;
      if (/\.\s*each\b/.test(tm[0])) {
        let p = tm.index + tm[0].length;
        while (p < rawTest.length && /\s/.test(rawTest[p])) p++;
        const isTaggedTemplate = rawTest[p] === '`';
        if (!isTaggedTemplate && maskedTest[p] === '(') {
          const closeTable = findMatchingForward(maskedTest, p, '(', ')');
          if (closeTable < 0) continue;
          p = closeTable + 1;
          while (p < maskedTest.length && /\s/.test(maskedTest[p])) p++;
        } else if (isTaggedTemplate) {
          while (p < maskedTest.length && maskedTest[p] !== '(') p++;
        }
        if (maskedTest[p] !== '(') continue;
        openParen = p;
      } else {
        openParen = maskedTest.indexOf('(', tm.index);
      }
      if (openParen < 0) continue;
      const closeParen = findMatchingForward(maskedTest, openParen, '(', ')');
      if (closeParen < 0) continue;
      testDeclRe.lastIndex = closeParen + 1;

      const args = splitTopLevelArgs(maskedTest, openParen + 1, closeParen);
      if (args.length < 2) continue;
      const callSlice = maskedTest.slice(openParen + 1, closeParen);
      const userEventCount = (callSlice.match(/\buserEvent\./g) || []).length;
      const userInstanceCount = (
        callSlice.match(
          /\buser\.(?:click|type|clear|selectOptions|keyboard|tab|hover|dblClick|tripleClick|paste|upload|pointer)\b/g,
        ) || []
      ).length;
      if (userEventCount >= 3 || userInstanceCount >= 12) {
        const lastArg = maskedTest.slice(args[args.length - 1].start, args[args.length - 1].end).trim();
        const optsArg = args.length >= 3 ? maskedTest.slice(args[1].start, args[1].end) : '';
        const hasTimeout =
          /^\d{4,6}$/.test(lastArg) ||
          /\btimeout\s*:\s*\d{4,6}\b/.test(optsArg) ||
          /\btimeout\s*:\s*\d{4,6}\b/.test(lastArg);
        if (!hasTimeout) {
          violations.push({
            rule: 'multistep-test-explicit-timeout',
            file: rel(repoRoot, testFile),
            line: findLineNumber(rawTest, tm.index),
            message: `Test with ${Math.max(userEventCount, userInstanceCount)} user interaction calls must specify explicit timeout (e.g. 15000) before closing ');'.`,
          });
        }
      }
    }
  }

  // 6. Workspace crates must all be documented in docs/subsystems/README.md markdown table
  const subsystemsReadme = path.join(repoRoot, 'docs', 'subsystems', 'README.md');
  if (fs.existsSync(cratesDir) && fs.existsSync(subsystemsReadme)) {
    const readmeText = fs.readFileSync(subsystemsReadme, 'utf8').replace(/<!--[\s\S]*?-->/g, '');
    const tableRows = readmeText
      .split(/\r?\n/)
      .filter((line) => {
        const trimmed = line.trim();
        if (!trimmed.startsWith('|')) return false;
        if (/^\|[\s|:-]+\|$/.test(trimmed)) return false;
        return (trimmed.match(/\|/g) || []).length >= 3;
      });
    for (const entry of fs.readdirSync(cratesDir, { withFileTypes: true })) {
      if (!entry.isDirectory()) continue;
      const escaped = entry.name.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
      const crateRe = new RegExp(`(?:src-tauri/crates/${escaped}/|\\b${escaped}\\b)`);
      if (!tableRows.some((row) => crateRe.test(row))) {
        violations.push({
          rule: 'subsystems-readme-sync',
          file: rel(repoRoot, subsystemsReadme),
          line: 1,
          message: `Workspace crate "${entry.name}" is missing from docs/subsystems/README.md subsystem table.`,
        });
      }
    }
  }

  // 7. Critical IPC calls in src/**/*.{ts,tsx} must not silently swallow errors (#373, #408, #413, #472, #601)
  const bridgeMethodNames = new Set([
    'refreshSecrets',
    'subscribeFuturesMarket',
    'getSettings',
    'saveSettings',
    'resetCorruptSettingsAndUnlock',
    'saveSecret',
    'saveSecretsBatch',
    'getSecretStatus',
    'testChannel',
    'testCoinGlassApiKey',
    'probeEndpoints',
    'getEndpointHealth',
    'listAlerts',
    'triggerDemoAlert',
    'dismissOverlay',
    'getInitialTicks',
    'onTickerBatch',
    'onAlertEvent',
    'onAlertToastSilentUpdate',
    'queryCopyLobby',
    'getCachedCopyLobby',
    'getTraderSnapshot',
    'getCachedTraderSnapshots',
    'listWatchedTraders',
    'upsertWatchedTrader',
    'removeWatchedTrader',
    'onTraderSnapshotUpdated',
    'onTraderPositionsDelta',
    'getDerivativesOverview',
    'listElfAnomalies',
    'getAnomalyRuleConfig',
    'getAnomalyWsStatus',
    'saveAnomalyRuleConfig',
    'resetCorruptAnomalyConfigAndUnlock',
    'listPriceAlertRules',
    'upsertPriceAlertRule',
    'deletePriceAlertRule',
    'onElfAnomalyEvent',
    'onLiquidationTick',
    'onAnomalyWsStatus',
    'onDerivativesOverviewUpdated',
    'onPollerSyncStatus',
    'getFuturesMarketSnapshot',
    'getFuturesWsStatus',
    'onFuturesKlineUpdate',
    'onFuturesDepthUpdate',
    'onFuturesTradeTick',
    'onFuturesMarkPriceUpdate',
    'onFuturesWsStatus',
    'onFuturesMarketBackfill',
    'onFuturesMarketBackfillError',
    'querySquareFeed',
    'getSquareComments',
    'listWatchedSquareCreators',
    'upsertWatchedSquareCreator',
    'removeWatchedSquareCreator',
    'listSquareBookmarks',
    'toggleSquareBookmark',
    'listCachedSquarePosts',
    'onSquareNewPost',
    'getPersonalAccountSnapshot',
    'comparePersonalWithTrader',
    'checkAppUpdate',
    'installAppUpdate',
    'onAppUpdateProgress',
    'getRuntimeProfile',
    'retryOpenPersistentDb',
    'getStrategyState',
    'saveStrategyConfig',
    'runStrategyBacktest',
    'compareStrategyPresets',
    'resetPaperPortfolio',
    'triggerStrategyKillSwitch',
    'testTestnetConnection',
    'onStrategyStateUpdated',
    'getMemeRadarState',
    'saveMemeSniperConfig',
    'scanGoldenDogsNow',
    'paperSnipeGoldenDog',
    'closePaperMemePosition',
    'resetPaperMemePortfolio',
    'onMemeRadarUpdated',
    'openExternalUrl',
    'getMobileMonitoringStatus',
    'requestMobileNotificationPermission',
    'setMobileBackgroundService',
    'openMobileBatteryOptimizationSettings',
    'openMobileNotificationSettings',
    'onMobileMonitoringStatus',
    'onAndroidNotificationStatus',
    'onSettingsUpdated',
    'onOverlayJumpSymbol',
  ]);
  const bridgeTypesPath = path.join(srcDir, 'bridge', 'types.ts');
  if (fs.existsSync(bridgeTypesPath)) {
    const typesText = fs.readFileSync(bridgeTypesPath, 'utf8');
    const ifaceMatch = typesText.match(/export\s+interface\s+BcmBridge\s*\{([\s\S]*?)^\}/m);
    if (ifaceMatch) {
      const methodRe = /^\s*([A-Za-z_][A-Za-z0-9_]*)\s*\??\s*\(/gm;
      let mm;
      while ((mm = methodRe.exec(ifaceMatch[1])) !== null) {
        bridgeMethodNames.add(mm[1]);
      }
    }
  }
  const criticalIpcPattern = new RegExp(
    `(?:\\b(?:defaultBridge|bridge)\\s*(?:\\?\\s*\\.\\s*|\\.\\s*)\\w+\\b|\\b(?:invoke|listen)\\s*(?:<|\\()|\\b(?:${Array.from(bridgeMethodNames).join('|')})\\b)`,
  );

  for (const file of listFilesRec(
    srcDir,
    (_f, n) => /\.[jt]sx?$/.test(n) && !/\.(test|spec)\.[jt]sx?$/.test(n),
  )) {
    const raw = fs.readFileSync(file, 'utf8');
    const masked = maskJsCommentsAndStringsPreservingLength(raw);
    const seenIndices = new Set();
    const recordViolation = (idx) => {
      if (seenIndices.has(idx)) return;
      seenIndices.add(idx);
      violations.push({
        rule: 'critical-ipc-empty-catch',
        file: rel(repoRoot, file),
        line: findLineNumber(raw, idx),
        message:
          'Critical IPC/bridge call silently swallows errors; log console.warn or surface failure state.',
      });
    };

    // 7a. try { ... } catch (...) { /* empty or silent return null/[]/void 0 */ }
    const tryCatchRe = /\bcatch\b(?:\s*\([^)]*\))?\s*\{/g;
    let m;
    while ((m = tryCatchRe.exec(masked)) !== null) {
      const openBrace = masked.indexOf('{', m.index);
      const closeBrace = findMatchingForward(masked, openBrace, '{', '}');
      if (closeBrace < 0) continue;
      if (!isSilentCatchBody(masked.slice(openBrace + 1, closeBrace))) continue;
      if (/bcm-ignore-empty-catch:/i.test(raw.slice(openBrace, closeBrace + 1))) continue;
      const tryBlock = findTryBlockBeforeCatch(masked, m.index);
      if (tryBlock && criticalIpcPattern.test(tryBlock)) {
        recordViolation(m.index);
      }
    }

    // 7b. <chain>.catch(() => {}) / .catch(() => null / [] / void 0)
    const dotCatchRe = /(?:\?\s*)?\.\s*catch\s*\(/g;
    while ((m = dotCatchRe.exec(masked)) !== null) {
      const openParen = masked.indexOf('(', m.index);
      const closeParen = findMatchingForward(masked, openParen, '(', ')');
      if (closeParen < 0) continue;
      const argMasked = masked.slice(openParen + 1, closeParen);
      if (!isSilentErrorHandler(argMasked)) continue;
      if (/bcm-ignore-empty-catch:/i.test(raw.slice(openParen, closeParen + 1))) continue;
      const chainText = extractMemberChainBefore(masked, m.index);
      if (criticalIpcPattern.test(chainText)) {
        recordViolation(m.index);
      }
    }

    // 7c. <chain>.then(onFulfilled, () => {})
    const dotThenRe = /(?:\?\s*)?\.\s*then\s*\(/g;
    while ((m = dotThenRe.exec(masked)) !== null) {
      const openParen = masked.indexOf('(', m.index);
      const closeParen = findMatchingForward(masked, openParen, '(', ')');
      if (closeParen < 0) continue;
      const args = splitTopLevelArgs(masked, openParen + 1, closeParen);
      if (args.length < 2) continue;
      const rejectArgMasked = masked.slice(args[1].start, args[1].end);
      if (!isSilentErrorHandler(rejectArgMasked)) continue;
      if (/bcm-ignore-empty-catch:/i.test(raw.slice(args[1].start, args[1].end))) continue;
      const chainText = extractMemberChainBefore(masked, m.index);
      if (criticalIpcPattern.test(chainText)) {
        recordViolation(m.index);
      }
    }
  }

  // 8. No uncontrolled target="_blank", target={'_blank'}, or window/globalThis/self.open( in src/
  if (fs.existsSync(srcDir)) {
    const srcFiles = listFilesRec(
      srcDir,
      (_f, n) =>
        (n.endsWith('.ts') || n.endsWith('.tsx')) &&
        !n.endsWith('.test.ts') &&
        !n.endsWith('.test.tsx'),
    );
    const unsafeOpenRe =
      /target\s*=\s*(?:["']_blank["']|\{\s*["']_blank["']\s*\})|\b(?:window|globalThis|self)\s*(?:\?\s*\.\s*|\.\s*)open\s*\(/g;
    for (const file of srcFiles) {
      const raw = fs.readFileSync(file, 'utf8');
      const text = maskJsCommentsAndStringsPreservingLength(raw, { keepStrings: true });
      let m;
      unsafeOpenRe.lastIndex = 0;
      while ((m = unsafeOpenRe.exec(text)) !== null) {
        violations.push({
          rule: 'no-uncontrolled-external-open',
          file: rel(repoRoot, file),
          line: findLineNumber(raw, m.index),
          message: `Disallowed raw "${m[0]}"; route external links through controlled bridge.openExternalUrl() / open_external_url.`,
        });
      }
    }
  }


  // 9. README showcase screenshots must have a consistent visual theme (no partial light/dark <picture> split or mixed light/dark PNGs)
  const rootReadme = path.join(repoRoot, 'README.md');
  if (fs.existsSync(rootReadme)) {
    const readmeText = fs.readFileSync(rootReadme, 'utf8');
    const screenshotImgs = [];
    const pictureBlocks = Array.from(readmeText.matchAll(/<picture>[\s\S]*?<\/picture>/gi));
    const hasPictureColorScheme = pictureBlocks.some((m) =>
      /prefers-color-scheme\s*:\s*(light|dark)/i.test(m[0]),
    );
    const allImgRe = /<img[^>]+src=["']((?:\.\/)?docs\/screenshots\/[^"']+\.png)["'][^>]*>/gi;
    let imgMatch;
    while ((imgMatch = allImgRe.exec(readmeText)) !== null) {
      screenshotImgs.push({ src: imgMatch[1], index: imgMatch.index });
    }
    const mdImgRe = /!\[[^\]]*\]\(((?:\.\/)?docs\/screenshots\/[^)\s"']+\.png)(?:\s+["'][^"']*["'])?\)/gi;
    while ((imgMatch = mdImgRe.exec(readmeText)) !== null) {
      screenshotImgs.push({ src: imgMatch[1], index: imgMatch.index });
    }
    screenshotImgs.sort((a, b) => a.index - b.index);
    if (hasPictureColorScheme && pictureBlocks.length < screenshotImgs.length) {
      violations.push({
        rule: 'readme-screenshot-theme-consistency',
        file: rel(repoRoot, rootReadme),
        line: findLineNumber(readmeText, pictureBlocks[0].index),
        message: `Partial prefers-color-scheme <picture> split detected (${pictureBlocks.length} of ${screenshotImgs.length} screenshots); either provide light+dark pairs for every screenshot or unify all screenshots to one theme.`,
      });
    }
    const themes = [];
    const seen = new Set();
    for (const item of screenshotImgs) {
      if (seen.has(item.src)) continue;
      seen.add(item.src);
      const absImg = path.join(repoRoot, item.src.replace(/^\.\//, ''));
      if (!fs.existsSync(absImg)) continue;
      const lum = computePngMeanLuminance(absImg);
      if (lum == null) continue;
      themes.push({ src: item.src, line: findLineNumber(readmeText, item.index), lum, polarity: lum >= 128 ? 'light' : 'dark' });
    }
    const polarities = new Set(themes.map((t) => t.polarity));
    if (polarities.size > 1) {
      const darkCount = themes.filter((t) => t.polarity === 'dark').length;
      const majority = darkCount >= themes.length - darkCount ? 'dark' : 'light';
      for (const t of themes) {
        if (t.polarity !== majority) {
          violations.push({
            rule: 'readme-screenshot-theme-consistency',
            file: rel(repoRoot, rootReadme),
            line: t.line,
            message: `Screenshot "${t.src}" is ${t.polarity} (mean luminance ${t.lum.toFixed(1)}) while the other README screenshots are ${majority}; unify all showcase screenshots to the same theme.`,
          });
        }
      }
    }
  }

  // 10. Rust struct fields annotated with `ts(optional)` must declare `skip_serializing_if` so None omits key instead of serializing `null` (#481)
  if (fs.existsSync(cratesDir)) {
    for (const entry of fs.readdirSync(cratesDir, { withFileTypes: true })) {
      if (!entry.isDirectory()) continue;
      const crateSrc = path.join(cratesDir, entry.name, 'src');
      for (const rsFile of listFilesRec(crateSrc, (_f, n) => n.endsWith('.rs'))) {
        const raw = fs.readFileSync(rsFile, 'utf8');
        const clean = maskRustCfgTestItems(stripCommentsAndStringsPreservingLines(raw));
        const lines = clean.split(/\r?\n/);
        for (let i = 0; i < lines.length; i++) {
          const fieldMatch = lines[i].match(
            /^\s*pub(?:\s*\([^)]*\))?\s+([A-Za-z_][A-Za-z0-9_]*)\s*:/,
          );
          if (!fieldMatch) continue;
          let k = i - 1;
          const attrLines = [];
          let bracketDepth = 0;
          while (k >= 0) {
            const line = lines[k];
            const trimmed = line.trim();
            if (!trimmed) {
              k--;
              continue;
            }
            if (bracketDepth > 0 || trimmed.startsWith('#') || trimmed.endsWith(']')) {
              attrLines.unshift(line);
              for (let c = line.length - 1; c >= 0; c--) {
                if (line[c] === ']') bracketDepth++;
                else if (line[c] === '[') bracketDepth = Math.max(0, bracketDepth - 1);
              }
              k--;
              continue;
            }
            break;
          }
          const header = attrLines.join('\n');
          if (/\bts\s*\([^)]*\boptional\b/.test(header) && !/\bskip_serializing_if\b/.test(header)) {
            violations.push({
              rule: 'ts-optional-skip-serializing-if',
              file: rel(repoRoot, rsFile),
              line: i + 1,
              message: `Field "${fieldMatch[1]}" uses ts(optional) without #[serde(skip_serializing_if = "Option::is_none")]; Rust will emit null instead of undefined.`,
            });
          }
        }
      }
    }
  }

  return violations;
}

export function runInvariantsCli(repoRoot = process.cwd()) {
  const violations = collectInvariantViolations(repoRoot);
  if (violations.length > 0) {
    console.error(`STATIC INVARIANTS FAILED (${violations.length} violation(s)):`);
    for (const v of violations) {
      console.error(`  [${v.rule}] ${v.file}:${v.line} - ${v.message}`);
    }
    return 1;
  }
  console.log('check-invariants.mjs: all 10 static invariants passed');
  return 0;
}

const isEntrypoint =
  process.argv[1] && pathToFileURL(path.resolve(process.argv[1])).href === import.meta.url;
if (isEntrypoint) {
  const code = runInvariantsCli(process.cwd());
  process.exit(code);
}
