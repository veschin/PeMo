import { BuildMode, BuildPaths } from './config/build/types';
import path from 'path';
import webpack from 'webpack';
import packageJson from './package.json';

import { buildWebpack } from './config/build';

interface EnvVariables {
  mode?: BuildMode;
  previewName?: string;
  port?: number;
}

const SUB_PATH_STATIC = '/app/notification';

export default (env: EnvVariables) => {
  const dynamicSubPath = env?.previewName;

  const subPath = dynamicSubPath ? `/app/review-notification-${dynamicSubPath}` : SUB_PATH_STATIC;

  const paths: BuildPaths = {
    output: path.resolve(__dirname, 'dist'),
    entry: path.resolve(__dirname, 'src', 'index.tsx'),
    html: path.resolve(__dirname, 'public', 'index.html'),
    public: path.resolve(__dirname, 'public'),
    src: path.resolve(__dirname, 'src'),
    constants: path.resolve(__dirname, './src/constants'),
    components: path.resolve(__dirname, './src/components'),
    assets: path.resolve(__dirname, './src/assets'),
    utils: path.resolve(__dirname, './src/utils'),
    pages: path.resolve(__dirname, './src/pages'),
    node_modules: path.resolve(__dirname, './node_modules'),
    subPath,
    root: path.resolve(__dirname, './node_modules'),
  };

  const config: webpack.Configuration = buildWebpack({
    mode: env.mode ?? 'development',
    port: env.port ?? 8081,
    paths,
  });

  if (!config.plugins) {
    config.plugins = [];
  }

  config.plugins.push(
    new webpack.container.ModuleFederationPlugin({
      name: 'notification',
      filename: 'remoteEntry.js',
      exposes: {
        './MessagesPage': './src/expose/exports/ExposeMessagePage',
        './MessagesConfiguratorPage': './src/expose/exports/ExposeMessagesConfiguratorPage',
      },
      shared: {
        ...packageJson.dependencies,
        react: {
          eager: true,
          singleton: true,
          version: '^18.3.0',
        },
        'react-dom': {
          eager: true,
          singleton: true,
          version: '^18.3.0',
        },
      },
    })
  );

  return config;
};
