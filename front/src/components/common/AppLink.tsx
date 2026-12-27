// In-app links (doc/05 §10): a plain click does what the app does, any other is left to the browser.

import {type ComponentProps, forwardRef, type MouseEvent} from 'react'
import {Link, type LinkProps, NavLink, type NavLinkProps} from 'react-router-dom'
import {TabsTrigger} from '@/components/ui/tabs'
import {isPlainClick, useAppNavigate} from '@/hooks/useAppNavigate'
import {type GalleryParamsPatch, useGalleryNav} from '@/hooks/useGalleryParams'
import {useUnsavedChanges} from '@/stores/unsavedChanges'

function useGuardedClick({to, replace, state, onClick}: Pick<LinkProps, 'to' | 'replace' | 'state' | 'onClick'>) {
    const go = useAppNavigate()
    return (e: MouseEvent<HTMLAnchorElement>) => {
        onClick?.(e)
        if (e.defaultPrevented || !isPlainClick(e) || !useUnsavedChanges.getState().save) return
        e.preventDefault()
        go(to, {replace, state})
    }
}

/** A `Link` that goes through the unsaved-changes guard. */
export const AppLink = forwardRef<HTMLAnchorElement, LinkProps>((props, ref) =>
    <Link {...props} ref={ref} onClick={useGuardedClick(props)}/>)
AppLink.displayName = 'AppLink'

export const AppNavLink = forwardRef<HTMLAnchorElement, NavLinkProps>((props, ref) =>
    <NavLink {...props} ref={ref} onClick={useGuardedClick(props)}/>)
AppNavLink.displayName = 'AppNavLink'

interface GalleryLinkProps extends Omit<LinkProps, 'to'> {
    patch: GalleryParamsPatch
    /** Runs first when the link opens in this tab. */
    onFollow?: () => void
}

/** A link to the gallery as `patch` changes it. */
export const GalleryLink = forwardRef<HTMLAnchorElement, GalleryLinkProps>(
    ({patch, onFollow, onClick, ...props}, ref) => {
        const {hrefFor, update} = useGalleryNav()
        return (
            <Link {...props} ref={ref} to={hrefFor(patch)} onClick={(e) => {
                onClick?.(e)
                if (e.defaultPrevented || !isPlainClick(e)) return
                e.preventDefault()
                onFollow?.()
                update(patch)
            }}/>
        )
    })
GalleryLink.displayName = 'GalleryLink'

/** A tab that is also a link, `?tab=<value>` unless `to` says otherwise; the `Tabs` still switches it. */
export function TabLink({value, to = `?tab=${value}`, children, ...props}: ComponentProps<typeof TabsTrigger> & { to?: string }) {
    return (
        // Radix switches on mouse down, whatever the modifier.
        <TabsTrigger {...props} value={value} asChild onMouseDown={(e) => {
            if (!isPlainClick(e)) e.preventDefault()
        }}>
            <Link to={to} replace onClick={(e) => {
                if (isPlainClick(e)) e.preventDefault()
            }}>{children}</Link>
        </TabsTrigger>
    )
}
