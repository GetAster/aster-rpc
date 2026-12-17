/**
 * Webpack plugin for `aster-gen`.
 *
 * Runs the scanner before each compile (`beforeCompile` hook). Users
 * add it once in `webpack.config.js`:
 *
 * ```js
 * const { AsterGenWebpackPlugin } = require('@aster-rpc/aster/webpack-plugin');
 *
 * module.exports = {
 *   plugins: [
 *     new AsterGenWebpackPlugin({
 *       project: 'tsconfig.json',
 *       out: 'aster-rpc.generated.ts',
 *     }),
 *   ],
 * };
 * ```
 *
 * Like the Vite plugin, this is a thin wrapper around the
 * programmatic {@link generate} entry point in `cli/gen.ts`.
 */
import { generate, ScanError } from '../cli/gen.js';
export class AsterGenWebpackPlugin {
    options;
    constructor(options) {
        this.options = options;
    }
    apply(compiler) {
        compiler.hooks.beforeCompile.tapAsync('@aster-rpc/aster:gen', (_params, cb) => {
            try {
                generate(this.options);
                cb();
            }
            catch (e) {
                if (e instanceof ScanError) {
                    const msg = `[aster-gen] ${e.message}`;
                    if (this.options.warnOnly) {
                        console.warn(msg);
                        cb();
                    }
                    else {
                        cb(new Error(msg));
                    }
                }
                else {
                    cb(e);
                }
            }
        });
    }
}
//# sourceMappingURL=webpack.js.map