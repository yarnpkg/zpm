import {tests} from 'pkg-tests-core';

const {startPackageServer, getPackageRegistry} = tests;

// Must run before the hooks and tests get declared, as they read their
// timeout from the configuration when they do
vi.setConfig({
  testTimeout: tests.TEST_TIMEOUT,
  hookTimeout: tests.TEST_TIMEOUT,
});

beforeEach(async () => {
  await startPackageServer();
  await getPackageRegistry();
});
