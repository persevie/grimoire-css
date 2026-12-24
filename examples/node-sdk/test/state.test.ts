import assert from 'node:assert/strict';
import test from 'node:test';
import { acceptsSnapshot } from '../public/state.js';

test('preview rejects stale project, epoch and revision responses', () => {
  const current = { id: 'northstar', epoch: 4, revision: 12 };
  assert.equal(acceptsSnapshot({ id: 'fieldnotes', epoch: 99, revision: 99 }, current, 'northstar'), false);
  assert.equal(acceptsSnapshot({ id: 'northstar', epoch: 3, revision: 900 }, current, 'northstar'), false);
  assert.equal(acceptsSnapshot({ id: 'northstar', epoch: 4, revision: 11 }, current, 'northstar'), false);
  assert.equal(acceptsSnapshot({ id: 'northstar', epoch: 4, revision: 12 }, current, 'northstar'), true);
  assert.equal(acceptsSnapshot({ id: 'northstar', epoch: 4, revision: 13 }, current, 'northstar'), true);
  assert.equal(acceptsSnapshot({ id: 'northstar', epoch: 5, revision: 1 }, current, 'northstar'), true);
  assert.equal(acceptsSnapshot(current, null, 'northstar'), true);
});
