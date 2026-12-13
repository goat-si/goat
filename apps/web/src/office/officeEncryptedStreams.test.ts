import { cbc } from "@noble/ciphers/aes.js";
import { sha256 } from "@noble/hashes/sha2.js";
import JSZip from "jszip";
import { describe, expect, it } from "vitest";
import { decryptOffice } from "./officeEncryption";
import { readOfficeEncryptedStreams } from "./officeEncryptedStreams";

const encoder = new TextEncoder();
const SECTOR = 512;
const FREE = 0xffffffff;
const END_OF_CHAIN = 0xfffffffe;
const FAT_SECT = 0xfffffffd;

function buildCfbVersion3(
  infoStream: Uint8Array,
  packageStream: Uint8Array,
  sizeHighBits = 0,
): ArrayBuffer {
  const infoSectors = Math.max(8, Math.ceil(infoStream.byteLength / SECTOR));
  const pkgSectors = Math.max(8, Math.ceil(packageStream.byteLength / SECTOR));
  const totalSectors = 2 + infoSectors + pkgSectors;
  if (totalSectors > 128) throw new Error("test helper supports up to 128 sectors");

  const bytes = new ArrayBuffer(SECTOR * (totalSectors + 1));
  const view = new DataView(bytes);
  view.setUint32(0, 0xd0cf11e0);
  view.setUint32(4, 0xa1b11ae1);
  view.setUint16(26, 3, true);
  view.setUint16(28, 0xfffe, true);
  view.setUint16(30, 9, true);
  view.setUint16(32, 6, true);
  view.setUint32(44, 1, true);
  view.setUint32(48, 1, true);
  view.setUint32(56, 4096, true);
  view.setUint32(60, END_OF_CHAIN, true);
  view.setUint32(68, END_OF_CHAIN, true);
  for (let offset = 76; offset < SECTOR; offset += 4) view.setUint32(offset, FREE, true);
  view.setUint32(76, 0, true);

  const fat = SECTOR;
  for (let id = 0; id < SECTOR / 4; id += 1) view.setUint32(fat + id * 4, FREE, true);
  view.setUint32(fat, FAT_SECT, true);
  view.setUint32(fat + 4, END_OF_CHAIN, true);

  const infoStart = 2;
  for (let i = 0; i < infoSectors; i += 1) {
    const id = infoStart + i;
    view.setUint32(fat + id * 4, i === infoSectors - 1 ? END_OF_CHAIN : id + 1, true);
  }
  const pkgStart = infoStart + infoSectors;
  for (let i = 0; i < pkgSectors; i += 1) {
    const id = pkgStart + i;
    view.setUint32(fat + id * 4, i === pkgSectors - 1 ? END_OF_CHAIN : id + 1, true);
  }

  const directory = SECTOR * 2;
  const entry = (index: number, name: string, type: number, start: number, size: number) => {
    const offset = directory + index * 128;
    for (let i = 0; i < name.length; i += 1) {
      view.setUint16(offset + i * 2, name.charCodeAt(i), true);
    }
    view.setUint16(offset + 64, (name.length + 1) * 2, true);
    view.setUint8(offset + 66, type);
    view.setUint32(offset + 68, FREE, true);
    view.setUint32(offset + 72, FREE, true);
    view.setUint32(offset + 76, FREE, true);
    view.setUint32(offset + 116, start, true);
    view.setUint32(offset + 120, size, true);
    view.setUint32(offset + 124, sizeHighBits, true);
  };
  entry(0, "Root Entry", 5, END_OF_CHAIN, 0);
  view.setUint32(directory + 76, 1, true);
  entry(1, "EncryptionInfo", 2, infoStart, infoStream.byteLength);
  view.setUint32(directory + 128 + 72, 2, true);
  entry(2, "EncryptedPackage", 2, pkgStart, packageStream.byteLength);

  new Uint8Array(bytes, SECTOR * (1 + infoStart), infoStream.byteLength).set(infoStream);
  new Uint8Array(bytes, SECTOR * (1 + pkgStart), packageStream.byteLength).set(packageStream);
  return bytes;
}

function toBase64(bytes: Uint8Array): string {
  return Buffer.from(bytes).toString("base64");
}

function utf16le(value: string): Uint8Array {
  const out = new Uint8Array(value.length * 2);
  const view = new DataView(out.buffer);
  for (let i = 0; i < value.length; i += 1) view.setUint16(i * 2, value.charCodeAt(i), true);
  return out;
}

function agileDeriveKey(
  password: string,
  salt: Uint8Array,
  spinCount: number,
  blockKey: Uint8Array,
  keyBytes: number,
): Uint8Array {
  const pass = utf16le(password);
  const initial = new Uint8Array(salt.length + pass.length);
  initial.set(salt, 0);
  initial.set(pass, salt.length);
  let hash = sha256(initial);
  const iter = new Uint8Array(4 + hash.length);
  const iterView = new DataView(iter.buffer);
  for (let i = 0; i < spinCount; i += 1) {
    iterView.setUint32(0, i, true);
    iter.set(hash, 4);
    hash = sha256(iter);
  }
  const final = new Uint8Array(hash.length + blockKey.length);
  final.set(hash, 0);
  final.set(blockKey, hash.length);
  const derived = sha256(final);
  const key = new Uint8Array(keyBytes);
  key.fill(0x36);
  key.set(derived.subarray(0, keyBytes), 0);
  return key;
}

function pad16(data: Uint8Array): Uint8Array {
  const rem = data.length % 16;
  if (rem === 0) return data;
  const out = new Uint8Array(data.length + (16 - rem));
  out.set(data, 0);
  return out;
}

function createAgileEncryptedDocx(plainZip: Uint8Array, password: string): ArrayBuffer {
  const keyDataSalt = new Uint8Array(16).fill(0x11);
  const keyEncryptorSalt = new Uint8Array(16).fill(0x22);
  const spinCount = 100;
  const secretKey = new Uint8Array(16).fill(0x5a);
  const verifierInput = new Uint8Array(16).fill(0x33);

  const verifierInputKey = agileDeriveKey(
    password,
    keyEncryptorSalt,
    spinCount,
    new Uint8Array([0xfe, 0xa7, 0xd2, 0x76, 0x3b, 0x4b, 0x9e, 0x79]),
    16,
  );
  const verifierValueKey = agileDeriveKey(
    password,
    keyEncryptorSalt,
    spinCount,
    new Uint8Array([0xd7, 0xaa, 0x0f, 0x6d, 0x30, 0x61, 0x34, 0x4e]),
    16,
  );
  const keyValueKey = agileDeriveKey(
    password,
    keyEncryptorSalt,
    spinCount,
    new Uint8Array([0x14, 0x6e, 0x0b, 0xe7, 0xab, 0xac, 0xd0, 0xd6]),
    16,
  );

  const encryptedVerifierHashInput = cbc(verifierInputKey, keyEncryptorSalt, {
    disablePadding: true,
  }).encrypt(verifierInput);
  const encryptedVerifierHashValue = cbc(verifierValueKey, keyEncryptorSalt, {
    disablePadding: true,
  }).encrypt(pad16(sha256(verifierInput)));
  const encryptedKeyValue = cbc(keyValueKey, keyEncryptorSalt, {
    disablePadding: true,
  }).encrypt(secretKey);

  const xml =
    `<?xml version="1.0" encoding="UTF-8"?>` +
    `<encryption xmlns="http://schemas.microsoft.com/office/2006/encryption" xmlns:p="http://schemas.microsoft.com/office/2006/keyEncryptor/password">` +
    `<keyData saltSize="16" blockSize="16" keyBits="128" hashSize="32" cipherAlgorithm="AES" cipherChaining="ChainingModeCBC" hashAlgorithm="SHA256" saltValue="${toBase64(keyDataSalt)}"/>` +
    `<keyEncryptors><keyEncryptor uri="http://schemas.microsoft.com/office/2006/keyEncryptor/password">` +
    `<p:encryptedKey spinCount="${spinCount}" saltSize="16" blockSize="16" keyBits="128" hashSize="32" cipherAlgorithm="AES" cipherChaining="ChainingModeCBC" hashAlgorithm="SHA256" ` +
    `saltValue="${toBase64(keyEncryptorSalt)}" encryptedVerifierHashInput="${toBase64(encryptedVerifierHashInput)}" encryptedVerifierHashValue="${toBase64(encryptedVerifierHashValue)}" encryptedKeyValue="${toBase64(encryptedKeyValue)}"/>` +
    `</keyEncryptor></keyEncryptors></encryption>` +
    " ".repeat(4096);

  const xmlBytes = encoder.encode(xml);
  const info = new Uint8Array(8 + xmlBytes.length);
  const infoView = new DataView(info.buffer);
  infoView.setUint16(0, 4, true);
  infoView.setUint16(2, 4, true);
  infoView.setUint32(4, 0x40, true);
  info.set(xmlBytes, 8);

  const paddedPlain = pad16(plainZip);
  const pkg = new Uint8Array(8 + paddedPlain.length);
  const pkgView = new DataView(pkg.buffer);
  pkgView.setUint32(0, plainZip.length, true);
  pkgView.setUint32(4, 0, true);

  for (let offset = 0, seg = 0; offset < paddedPlain.length; offset += 4096, seg += 1) {
    const chunk = paddedPlain.subarray(offset, Math.min(offset + 4096, paddedPlain.length));
    const ivInput = new Uint8Array(keyDataSalt.length + 4);
    ivInput.set(keyDataSalt, 0);
    new DataView(ivInput.buffer).setUint32(keyDataSalt.length, seg, true);
    const iv = sha256(ivInput).subarray(0, 16);
    const encrypted = cbc(secretKey, iv, { disablePadding: true }).encrypt(chunk);
    pkg.set(encrypted, 8 + offset);
  }

  return buildCfbVersion3(info, pkg);
}

describe("officeEncryptedStreams & officeEncryption", () => {
  it("ignores upper 32 stream-size bits in version 3 CFB containers", () => {
    const info = new Uint8Array(4096).fill(1);
    const pkg = new Uint8Array(4096).fill(2);
    const streams = readOfficeEncryptedStreams(buildCfbVersion3(info, pkg, 0xdeadbeef));
    expect(streams.info).toEqual(info);
    expect(streams.package).toEqual(pkg);
  });

  it("decrypts an Agile AES-128-CBC Open XML package with the right password and rejects wrong passwords", async () => {
    const zip = new JSZip();
    zip.file("word/document.xml", `<w:document>${" ".repeat(4500)}</w:document>`);
    const plainZip = await zip.generateAsync({ type: "uint8array", compression: "STORE" });
    const encrypted = createAgileEncryptedDocx(plainZip, "secret-pass");

    expect(() => decryptOffice(encrypted, "wrong-pass")).toThrow();
    const decrypted = decryptOffice(encrypted, "secret-pass");
    expect(new Uint8Array(decrypted)).toEqual(plainZip);
  });
});
