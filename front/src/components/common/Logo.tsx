import {useThemeStore} from '@/stores/theme'
import {APP_BASE} from '@/lib/constants'
import {cn} from '@/lib/utils'

/** Archypix wordmark; light/dark artwork from the theme store, resolved against `APP_BASE` so any
 *  path prefix and nested route (public share page) works. */
export function Logo({className}: { className?: string }) {
    const theme = useThemeStore((s) => s.theme)
    return (
        <img
            src={new URL(theme === 'light' ? 'logo-light.svg' : 'logo-dark.svg', APP_BASE).href}
            alt="Archypix"
            className={cn('h-5 w-auto', className)}
        />
    )
}
