import {BookOpen, CreditCard, ExternalLink, Globe} from 'lucide-react'
import {DropdownMenuItem, DropdownMenuSeparator} from '@/components/ui/dropdown-menu'
import {MENU_LINKS, type MenuLink} from '@/lib/constants'

const ICONS: Record<MenuLink['icon'], typeof Globe> = {
    globe: Globe,
    'credit-card': CreditCard,
    book: BookOpen,
    'external-link': ExternalLink,
}

/** `VITE_MENU_LINKS` as a user-menu group, closed by a separator; nothing when none are configured. */
export function MenuLinkItems() {
    if (!MENU_LINKS.length) return null
    return (
        <>
            {MENU_LINKS.map(({label, url, icon}) => {
                const Icon = ICONS[icon]
                return (
                    <DropdownMenuItem key={url} asChild>
                        <a href={url}>
                            <Icon className="mr-2 h-4 w-4"/>
                            {label}
                        </a>
                    </DropdownMenuItem>
                )
            })}
            <DropdownMenuSeparator/>
        </>
    )
}

/** `VITE_MENU_LINKS` as discreet footer links, for pages without the user menu. */
export function MenuLinksFooter() {
    if (!MENU_LINKS.length) return null
    return (
        <nav className="mt-6 flex flex-wrap justify-center gap-x-4 gap-y-1 text-xs text-muted-foreground">
            {MENU_LINKS.map(({label, url, icon}) => {
                const Icon = ICONS[icon]
                return (
                    <a key={url} href={url} className="inline-flex items-center gap-1 transition-colors hover:text-foreground">
                        <Icon className="h-3 w-3"/>
                        {label}
                    </a>
                )
            })}
        </nav>
    )
}
