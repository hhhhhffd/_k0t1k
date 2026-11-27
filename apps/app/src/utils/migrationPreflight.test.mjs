import { test } from 'node:test'
import assert from 'node:assert/strict'
import { pinnedConflicts } from './migrationPreflight.ts'

const root = (projectId, id, dependencies = []) => ({ platform: 'modrinth', projectId, id, dependencies })
const dep = (projectId, versionId) => ({ projectId, versionId, kind: 'required' })

test('detects conflicting pins across roots and against selected versions', () => {
  assert.deepEqual(pinnedConflicts([root('a', '1', [dep('lib', '10')]), root('b', '1', [dep('lib', '20')])]), ['modrinth:lib: 10 / 20'])
  assert.deepEqual(pinnedConflicts([root('lib', '20'), root('b', '1', [dep('lib', '10')])]), ['modrinth:lib: 20 / 10'])
  assert.deepEqual(pinnedConflicts([root('a', '1', [dep('lib', '10')]), root('b', '1', [dep('lib', '10')])]), [])
})

test('does not accept an unidentifiable pinned dependency', () => {
  assert.equal(pinnedConflicts([root('a', '1', [dep(null, '10')])]).length, 1)
})
