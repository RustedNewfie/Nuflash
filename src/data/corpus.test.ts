import test from 'node:test';
import assert from 'node:assert/strict';
import corpusData from '../../tests/corpus/firmware_corpus.json';
import { evaluateCorpus } from './flasherEngine';
import type { CorpusCase } from '../types/nuflash';

test('shared firmware corpus matches Rust expectations and exact error codes', () => {
  const cases = corpusData as CorpusCase[];
  const summary = evaluateCorpus(cases);
  assert.equal(summary.total, 28);
  assert.equal(
    summary.failed,
    0,
    `Expected 0 corpus failures, got ${JSON.stringify(summary.results.filter((r) => !r.ok))}`,
  );
  assert.equal(summary.passed, summary.total);
});
