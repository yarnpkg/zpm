import {defineConfig} from 'vitest/config';

// eslint-disable-next-line arca/no-default-export
export default defineConfig({
  test: {
    globals: true,
    include: [`pkg-tests-specs/sources/**/*.test.{js,ts}`],
    setupFiles: [`./yarn.setup.ts`],
  },
});
