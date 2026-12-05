import { test } from 'node:test';
import assert from 'node:assert/strict';
import { chapterCfi, chapterFromCfi, decodeTextCfi, encodeTextCfi } from '../ui/src/lib/cfi.ts';

test('text CFI round-trips a chapter path and offset', () => {
  const cfi = encodeTextCfi(2, [2, 1], 42);
  assert.equal(cfi, 'epubcfi(/6/6!/4/2/1:42)');
  assert.deepEqual(decodeTextCfi(cfi), { chapter: 2, steps: [2, 1], offset: 42 });
  assert.equal(chapterFromCfi(cfi), 2);
});

test('chapter-start CFI remains valid and decodes without a text offset', () => {
  assert.equal(chapterCfi(0), 'epubcfi(/6/2!/4)');
  assert.equal(chapterFromCfi('epubcfi(/6/8)'), 3);
  assert.equal(decodeTextCfi('epubcfi(/6/8!/4)'), null);
});

test('malformed CFIs are refused', () => {
  assert.equal(decodeTextCfi('epubcfi(/6)'), null);
  assert.equal(decodeTextCfi('epubcfi(/6/6!/4/2:4)'), null);
  assert.equal(decodeTextCfi('epubcfi(/6/6!/4/2/1:-1)'), null);
  assert.throws(() => encodeTextCfi(-1, [1], 0));
  assert.throws(() => encodeTextCfi(0, [], 0));
  assert.throws(() => encodeTextCfi(0, [1], -3));
});
