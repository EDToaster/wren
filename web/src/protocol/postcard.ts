/**
 * Minimal, dependency-free `postcard` (v1) serializer / deserializer.
 *
 * Wire rules (see https://postcard.jamesmunns.com/wire-format):
 *  - `u8` / `i8`             : one raw byte (i8 is two's complement, NOT zigzag)
 *  - `u16` / `u32` / `u64`   : unsigned LEB128 varint (max 3 / 5 / 10 bytes)
 *  - `i16` / `i32` / `i64`   : zigzag, then LEB128 varint
 *  - `bool`                  : 0x00 / 0x01 (anything else is an error)
 *  - `Option<T>`             : 0x00 = None, 0x01 followed by T = Some
 *  - `Vec<T>` / seq          : varint(usize) length, then elements
 *  - enum                    : varint(u32) discriminant, then variant payload
 *  - struct / tuple          : fields in declaration order, no tags or padding
 */

export class PostcardError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "PostcardError";
  }
}

const U16_MAX = 0xffff;
const U32_MAX = 0xffff_ffff;
const U64_MAX = (1n << 64n) - 1n;

function assertInt(value: number, min: number, max: number, ty: string): void {
  if (!Number.isInteger(value) || value < min || value > max) {
    throw new PostcardError(`${ty} out of range: ${value}`);
  }
}

export class PostcardWriter {
  private buf: number[] = [];

  get length(): number {
    return this.buf.length;
  }

  finish(): Uint8Array {
    return Uint8Array.from(this.buf);
  }

  u8(value: number): this {
    assertInt(value, 0, 0xff, "u8");
    this.buf.push(value);
    return this;
  }

  i8(value: number): this {
    assertInt(value, -128, 127, "i8");
    this.buf.push(value & 0xff);
    return this;
  }

  bool(value: boolean): this {
    this.buf.push(value ? 1 : 0);
    return this;
  }

  /** Unsigned LEB128 varint for values that fit in a JS safe integer. */
  private varintNumber(value: number): void {
    let v = value;
    while (v >= 0x80) {
      this.buf.push((v % 0x80) | 0x80);
      v = Math.floor(v / 0x80);
    }
    this.buf.push(v);
  }

  u16(value: number): this {
    assertInt(value, 0, U16_MAX, "u16");
    this.varintNumber(value);
    return this;
  }

  u32(value: number): this {
    assertInt(value, 0, U32_MAX, "u32");
    this.varintNumber(value);
    return this;
  }

  u64(value: bigint | number): this {
    let v = BigInt(value);
    if (v < 0n || v > U64_MAX) throw new PostcardError(`u64 out of range: ${v}`);
    while (v >= 0x80n) {
      this.buf.push(Number(v & 0x7fn) | 0x80);
      v >>= 7n;
    }
    this.buf.push(Number(v));
    return this;
  }

  i16(value: number): this {
    assertInt(value, -0x8000, 0x7fff, "i16");
    return this.u16(zigzagEncode32(value));
  }

  i32(value: number): this {
    assertInt(value, -0x8000_0000, 0x7fff_ffff, "i32");
    return this.u32(zigzagEncode32(value));
  }

  i64(value: bigint | number): this {
    const v = BigInt(value);
    if (v < -(1n << 63n) || v >= 1n << 63n) throw new PostcardError(`i64 out of range: ${v}`);
    return this.u64(v >= 0n ? v << 1n : ((-v) << 1n) - 1n);
  }

  /** `usize` (sequence lengths) — varint. */
  usize(value: number): this {
    return this.u32(value);
  }

  /** Enum discriminant — varint(u32). */
  variant(index: number): this {
    return this.u32(index);
  }

  option<T>(value: T | null | undefined, write: (w: this, v: T) => void): this {
    if (value === null || value === undefined) {
      this.buf.push(0);
    } else {
      this.buf.push(1);
      write(this, value);
    }
    return this;
  }

  seq<T>(items: readonly T[], write: (w: this, v: T) => void): this {
    this.usize(items.length);
    for (const item of items) write(this, item);
    return this;
  }

  bytes(data: Uint8Array): this {
    this.usize(data.length);
    for (const b of data) this.buf.push(b);
    return this;
  }

  string(value: string): this {
    return this.bytes(new TextEncoder().encode(value));
  }
}

export class PostcardReader {
  private pos = 0;

  constructor(private readonly data: Uint8Array) {}

  get remaining(): number {
    return this.data.length - this.pos;
  }

  /** Throws if any bytes were left unconsumed. */
  end(): void {
    if (this.pos !== this.data.length) {
      throw new PostcardError(`trailing bytes: ${this.data.length - this.pos}`);
    }
  }

  private byte(): number {
    if (this.pos >= this.data.length) throw new PostcardError("unexpected end of input");
    return this.data[this.pos++]!;
  }

  u8(): number {
    return this.byte();
  }

  i8(): number {
    const b = this.byte();
    return b >= 0x80 ? b - 0x100 : b;
  }

  bool(): boolean {
    const b = this.byte();
    if (b === 0) return false;
    if (b === 1) return true;
    throw new PostcardError(`invalid bool byte 0x${b.toString(16)}`);
  }

  private varintBig(maxBytes: number, max: bigint, ty: string): bigint {
    let result = 0n;
    let shift = 0n;
    for (let i = 0; i < maxBytes; i++) {
      const b = this.byte();
      result |= BigInt(b & 0x7f) << shift;
      if ((b & 0x80) === 0) {
        if (result > max) throw new PostcardError(`${ty} varint overflow`);
        return result;
      }
      shift += 7n;
    }
    throw new PostcardError(`${ty} varint too long`);
  }

  private varintNumber(maxBytes: number, max: number, ty: string): number {
    let result = 0;
    let mul = 1;
    for (let i = 0; i < maxBytes; i++) {
      const b = this.byte();
      result += (b & 0x7f) * mul;
      if ((b & 0x80) === 0) {
        if (result > max) throw new PostcardError(`${ty} varint overflow`);
        return result;
      }
      mul *= 0x80;
    }
    throw new PostcardError(`${ty} varint too long`);
  }

  u16(): number {
    return this.varintNumber(3, U16_MAX, "u16");
  }

  u32(): number {
    return this.varintNumber(5, U32_MAX, "u32");
  }

  u64(): bigint {
    return this.varintBig(10, U64_MAX, "u64");
  }

  i16(): number {
    return zigzagDecode(this.u16());
  }

  i32(): number {
    return zigzagDecode(this.u32());
  }

  i64(): bigint {
    const z = this.u64();
    return (z & 1n) === 0n ? z >> 1n : -((z + 1n) >> 1n);
  }

  usize(): number {
    return this.u32();
  }

  variant(): number {
    return this.u32();
  }

  option<T>(read: (r: this) => T): T | null {
    const tag = this.byte();
    if (tag === 0) return null;
    if (tag === 1) return read(this);
    throw new PostcardError(`invalid Option tag 0x${tag.toString(16)}`);
  }

  seq<T>(read: (r: this) => T, maxLen = Number.MAX_SAFE_INTEGER): T[] {
    const len = this.usize();
    if (len > maxLen) throw new PostcardError(`sequence length ${len} exceeds capacity ${maxLen}`);
    const out: T[] = [];
    for (let i = 0; i < len; i++) out.push(read(this));
    return out;
  }

  bytes(): Uint8Array {
    const len = this.usize();
    if (len > this.remaining) throw new PostcardError("unexpected end of input");
    const out = this.data.slice(this.pos, this.pos + len);
    this.pos += len;
    return out;
  }

  string(): string {
    return new TextDecoder("utf-8", { fatal: true }).decode(this.bytes());
  }
}

function zigzagEncode32(value: number): number {
  return value >= 0 ? value * 2 : -value * 2 - 1;
}

function zigzagDecode(z: number): number {
  return z % 2 === 0 ? z / 2 : -(z + 1) / 2;
}

/** Formats bytes as lowercase space-separated hex, e.g. `"05 00 e3 00"`. */
export function toHex(bytes: Uint8Array, sep = " "): string {
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join(sep);
}

/** Parses hex with optional whitespace / `0x` prefixes. */
export function fromHex(hex: string): Uint8Array {
  const clean = hex.replace(/0x/gi, "").replace(/[^0-9a-f]/gi, "");
  if (clean.length % 2 !== 0) throw new PostcardError("odd-length hex string");
  const out = new Uint8Array(clean.length / 2);
  for (let i = 0; i < out.length; i++) out[i] = parseInt(clean.slice(i * 2, i * 2 + 2), 16);
  return out;
}
