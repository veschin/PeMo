process.env.TZ = 'UTC';

import type { JestConfigWithTsJest } from 'ts-jest';

import { defaultsESM as tsjPreset } from 'ts-jest/presets';

const jestConfig: JestConfigWithTsJest = {
  testEnvironment: 'jsdom',
  setupFilesAfterEnv: ['./config/tests/jest.setup.js'],
  setupFiles: ['./config/tests/jest.polyfills.js'],
  testEnvironmentOptions: {
    customExportConditions: [''],
  },
  moduleDirectories: ['node_modules', 'utils', __dirname],
  transform: {
    ...tsjPreset.transform,
    '^.+\\.tsx?$': ['ts-jest', { diagnostics: false, useESM: true }],
    '^.+\\.svg$': 'jest-transformer-svg',
    '\\.(jpg|jpeg|png|gif|eot|otf|webp|svg|ttf|woff|woff2|mp4|webm|wav|mp3|m4a|aac|oga)$':
      '<rootDir>/config/tests/fileTransformer.js',
  },
  moduleNameMapper: {
    '^@assets(.*)$': '<rootDir>/src/assets$1',
    '^@components(.*)$': '<rootDir>/src/components$1',
    '^@constants(.*)$': '<rootDir>/src/constants$1',
    '^@pages(.*)$': '<rootDir>/src/pages$1',
    '^@src(.*)$': '<rootDir>/src$1',
    '^@utils(.*)$': '<rootDir>/src/utils$1',
    '^.+\\.(css|less|scss)$': 'babel-jest',
    uuid: require.resolve('uuid'),
  },
  reporters: ['default', 'jest-sonar'],
  maxWorkers: 1,
};

export default jestConfig;
