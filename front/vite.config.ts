import {defineConfig} from 'vite'
import react from '@vitejs/plugin-react'
import tailwindcss from '@tailwindcss/vite'
import path from 'path'
import {readFileSync} from 'fs'

const pkg = JSON.parse(readFileSync(new URL('./package.json', import.meta.url), 'utf8')) as {version: string}
const sha = process.env.GIT_SHA?.slice(0, 12)

// https://vite.dev/config/
export default defineConfig({
    // Relative assets: `<base href>` (set at container start) picks the path prefix (feature 41 §5.1).
    base: './',
    define: {
        __APP_VERSION__: JSON.stringify(sha ? `${pkg.version} (${sha})` : pkg.version),
    },
    plugins: [
        react(),
        tailwindcss(),
    ],
    resolve: {
        alias: {
            '@': path.resolve(import.meta.dirname, './src'),
        },
    },
})
