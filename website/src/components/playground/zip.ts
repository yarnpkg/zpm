const END_OF_CENTRAL_DIRECTORY = 0x06054b50;
const CENTRAL_DIRECTORY_ENTRY = 0x02014b50;

const METHOD_STORED = 0;
const METHOD_DEFLATE = 8;

/**
 * Extracts a single file out of a zip archive. Only what Yarn's release
 * archives need is supported: stored or deflated entries, no zip64.
 */
export async function extractZipEntry(archive: Uint8Array, name: string): Promise<Uint8Array> {
  const view = new DataView(archive.buffer, archive.byteOffset, archive.byteLength);

  // The end-of-central-directory record sits at the very end of the archive,
  // only followed by an optional comment of at most 64KiB.
  let end = -1;
  for (let offset = archive.length - 22; offset >= Math.max(0, archive.length - 22 - 0xffff); offset--) {
    if (view.getUint32(offset, true) === END_OF_CENTRAL_DIRECTORY) {
      end = offset;
      break;
    }
  }

  if (end === -1)
    throw new Error(`Invalid zip archive`);

  const entryCount = view.getUint16(end + 10, true);
  const decoder = new TextDecoder();

  let offset = view.getUint32(end + 16, true);

  for (let index = 0; index < entryCount; index++) {
    if (view.getUint32(offset, true) !== CENTRAL_DIRECTORY_ENTRY)
      throw new Error(`Invalid zip archive`);

    const method = view.getUint16(offset + 10, true);
    const compressedSize = view.getUint32(offset + 20, true);
    const nameLength = view.getUint16(offset + 28, true);
    const extraLength = view.getUint16(offset + 30, true);
    const commentLength = view.getUint16(offset + 32, true);
    const localOffset = view.getUint32(offset + 42, true);

    const entryName = decoder.decode(archive.subarray(offset + 46, offset + 46 + nameLength));

    if (entryName === name) {
      // The local header repeats the name and has its own extra field.
      const dataOffset = localOffset + 30 + view.getUint16(localOffset + 26, true) + view.getUint16(localOffset + 28, true);
      const data = archive.subarray(dataOffset, dataOffset + compressedSize);

      if (method === METHOD_STORED)
        return data;

      if (method !== METHOD_DEFLATE)
        throw new Error(`Unsupported zip compression method (${method})`);

      const inflated = new Blob([data as BlobPart]).stream().pipeThrough(new DecompressionStream(`deflate-raw`));
      return new Uint8Array(await new Response(inflated).arrayBuffer());
    }

    offset += 46 + nameLength + extraLength + commentLength;
  }

  throw new Error(`Couldn't find ${name} in the archive`);
}
