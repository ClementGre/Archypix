import {useState} from 'react'
import {useLocation, useNavigate} from 'react-router-dom'
import {TERMS} from '@/lib/terms'
import {useQueryClient} from '@tanstack/react-query'
import {
    ArrowLeft,
    Boxes,
    Compass,
    Download,
    Images,
    Info,
    Keyboard,
    LogOut,
    Moon,
    Network,
    PanelLeft,
    PanelRight,
    RefreshCw,
    Settings,
    Shield,
    SlidersHorizontal,
    Sun,
    Upload,
    User as UserIcon,
    Wand2,
} from 'lucide-react'
import {Button} from '@/components/ui/button'
import {Switch} from '@/components/ui/switch'
import {Avatar, AvatarFallback} from '@/components/ui/avatar'
import {
    DropdownMenu,
    DropdownMenuContent,
    DropdownMenuItem,
    DropdownMenuLabel,
    DropdownMenuSeparator,
    DropdownMenuShortcut,
    DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import {AppLink, AppNavLink} from '@/components/common/AppLink'
import {Logo} from '@/components/common/Logo'
import {useAuthStore} from '@/stores/auth'
import {useThemeStore} from '@/stores/theme'
import {useUIStore} from '@/stores/ui'
import {useUploadStore} from '@/stores/upload'
import {useAppNavigate} from '@/hooks/useAppNavigate'
import {useIsMobile} from '@/hooks/useMediaQuery'
import {useShortcuts} from '@/hooks/useShortcuts'
import {isGalleryPath, type LeftPanelTab, useGalleryNav} from '@/hooks/useGalleryParams'
import {logout} from '@/api/auth'
import {AboutDialog} from './AboutDialog'
import {ShortcutsDialog} from './ShortcutsDialog'
import {MenuLinkItems} from '@/components/common/MenuLinks'
import {ShowAllChip} from '@/components/photos/SensitiveVeil'
import {notify} from '@/stores/history'
import {cn, listText} from '@/lib/utils'
import {toast} from 'sonner'
import {install, useInstallMode} from '@/lib/pwa'
import {useTourStore} from '@/stores/tour'
import {useAdvancedUi} from '@/hooks/useSettings'

interface NavItem {
    to: string
    label: string
    icon: typeof Images
    end?: boolean
    adminOnly?: boolean
    /** `data-tour` anchor (feature 41 §3.2). */
    tour?: string
}

const NAV: NavItem[] = [
    {to: '/', label: 'Gallery', icon: Images, end: true},
    {to: '/tagging', label: TERMS.automations, icon: Wand2, tour: 'nav-automations'},
    {to: '/models', label: TERMS.smartGroups, icon: Boxes, tour: 'nav-smart-groups'},
]

/** What Refresh reloads: query key → its name in the message. */
const REFRESHED: Record<string, string> = {
    pictures: 'photos', tags: 'tags', hierarchies: 'folders', shares: 'shares',
    tagging: TERMS.automations.toLowerCase(), storage: 'storage', activity: 'activity',
}

function initials(name: string): string {
    return name
        .split(/\s+/)
        .filter(Boolean)
        .slice(0, 2)
        .map((w) => w[0]?.toUpperCase())
        .join('')
}

/** Single unified top bar: nav + sidebar toggles + gallery search/filters + user. */
export function TopBar() {
    const user = useAuthStore((s) => s.user)
    const instance = useAuthStore((s) => s.instance)
    const isResolver = useAuthStore((s) => s.isResolver)
    const theme = useThemeStore((s) => s.theme)
    const toggleTheme = useThemeStore((s) => s.toggle)
    const {leftSidebarOpen, rightSidebarOpen, mobileDrawer, toggleLeft, toggleRight, toggleMobileDrawer} = useUIStore()
    const openUpload = useUploadStore((s) => s.openDialog)
    const navigate = useNavigate()
    const queryClient = useQueryClient()
    const isMobile = useIsMobile()
    const isGallery = isGalleryPath(useLocation().pathname)
    const go = useAppNavigate()

    // Manual catch-all refresh — for the residual cases proper invalidation can't cover
    // (asynchronous pipeline re-tagging / federated share delivery that lands after the settle pass).
    const refreshAll = async () => {
        const shown = (key: string) => queryClient.getQueryCache().findAll({queryKey: [key], type: 'active'})
        const kinds = Object.keys(REFRESHED).filter((key) => shown(key).length)
        await Promise.all(Object.keys(REFRESHED).map((key) => queryClient.invalidateQueries({queryKey: [key]})))
        const failed = kinds.filter((key) => shown(key).some((q) => q.state.status === 'error'))
        const names = (keys: string[]) => listText(keys.map((key) => REFRESHED[key]))
        if (failed.length) toast.error(`Could not refresh ${names(failed)}`)
        else notify(`Refreshed ${names(kinds)}`)
    }

    const items = NAV.filter((n) => !n.adminOnly || user?.is_admin)
    const [advanced, setAdvanced] = useAdvancedUi()
    const installMode = useInstallMode()
    const startTour = useTourStore((s) => s.start)
    const tourMenu = useTourStore((s) => s.userMenu)
    const [menuOpen, setMenuOpen] = useState(false)
    const [aboutOpen, setAboutOpen] = useState(false)
    const [shortcutsOpen, setShortcutsOpen] = useState(false)

    // On mobile the toggles drive the overlay drawers; on desktop the docked panels.
    const onToggleLeft = () => (isMobile ? toggleMobileDrawer('left') : toggleLeft())
    const onToggleRight = () => (isMobile ? toggleMobileDrawer('right') : toggleRight())
    const leftActive = isMobile ? mobileDrawer === 'left' : leftSidebarOpen
    const rightActive = isMobile ? mobileDrawer === 'right' : rightSidebarOpen

    const {update, hrefFor} = useGalleryNav()
    const goPanel = (panel: LeftPanelTab) => () => {
        if (isGallery) update({panel})
        else go(hrefFor({panel}))
        if (isMobile) useUIStore.getState().openMobileDrawer('left')
        else useUIStore.getState().setLeftOpen(true)
    }
    useShortcuts({
        help: () => {
            // Nothing outside the full-screen element shows.
            if (document.fullscreenElement) void document.exitFullscreen()
            setShortcutsOpen(true)
        },
        goGallery: () => go('/'),
        goTags: goPanel('tags'),
        goSharedWithMe: goPanel('incoming'),
        goSharedByMe: goPanel('outgoing'),
        goHierarchies: goPanel('hierarchies'),
        goAutomations: () => go('/tagging'),
        goSmartGroups: () => go('/models'),
        goSettings: () => go('/settings'),
        leftPanel: isGallery && onToggleLeft,
        detailsPanel: isGallery && onToggleRight,
        upload: isGallery && (() => openUpload()),
        refresh: isGallery && refreshAll,
    })

    const handleLogout = async () => {
        await logout()
        // Drop every cached query so the next session never sees the previous user's data.
        queryClient.clear()
        navigate('/login', {replace: true})
    }

    return (
        <header className="sticky top-0 z-10 flex h-topbar shrink-0 items-center gap-1 border-b border-border bg-sidebar px-2 sm:px-3">
            {isGallery && (
                <Button
                    variant="ghost"
                    size="icon"
                    onClick={onToggleLeft}
                    aria-label="Toggle tags panel"
                    className={cn('shrink-0', leftActive && 'text-primary')}
                >
                    <PanelLeft className="h-4 w-4"/>
                </Button>
            )}

            {/* An installed app has no browser back button. */}
            {!isGallery && isMobile && (
                <Button variant="ghost" size="icon" aria-label="Back" className="shrink-0"
                        onClick={() => (window.history.length > 1 ? navigate(-1) : go('/'))}>
                    <ArrowLeft className="h-4 w-4"/>
                </Button>
            )}

            <AppLink to="/" aria-label="Archypix home" className="shrink-0">
                <Logo/>
            </AppLink>

            {/* Primary nav — collapses into the user menu on mobile. */}
            <nav className="ml-1 hidden items-center gap-0.5 md:flex">
                {items.map(({to, label, icon: Icon, end, tour}) => (
                    <AppNavLink
                        key={to}
                        data-tour={tour}
                        to={to}
                        end={end}
                        title={label}
                        aria-label={label}
                        className={({isActive}) =>
                            cn(
                                'flex h-8 w-8 items-center justify-center rounded-md transition-colors',
                                isActive ? 'bg-primary/10 text-primary' : 'text-muted-foreground hover:bg-muted hover:text-foreground',
                            )
                        }
                    >
                        <Icon className="h-4 w-4"/>
                    </AppNavLink>
                ))}
            </nav>

            {/* Spacer — gallery filters/sort now live in the grid header (see PhotoGrid). */}
            <div className="min-w-0 flex-1"/>

            <div className="flex shrink-0 items-center gap-0.5 sm:gap-1">
                <ShowAllChip/>
                {isGallery && (
                    <Button
                        variant="ghost"
                        size="icon"
                        onClick={refreshAll}
                        title="Refresh"
                        aria-label="Refresh"
                        className="text-muted-foreground hover:text-foreground"
                    >
                        <RefreshCw className="h-4 w-4"/>
                    </Button>
                )}
                {isGallery && (
                    <Button
                        variant="ghost"
                        size="sm"
                        onClick={() => openUpload()}
                        data-tour="upload"
                        className="gap-1.5 text-muted-foreground hover:text-foreground"
                    >
                        <Upload className="h-4 w-4"/>
                        <span className="hidden sm:inline">Upload</span>
                    </Button>
                )}
                {/* On mobile a single tap opens the details drawer and multi-select uses the
                    floating bar, so this toggle is only useful on desktop. */}
                {isGallery && !isMobile && (
                    <Button
                        variant="ghost"
                        size="icon"
                        onClick={onToggleRight}
                        aria-label="Toggle details panel"
                        className={cn(rightActive && 'text-primary')}
                    >
                        <PanelRight className="h-4 w-4"/>
                    </Button>
                )}

                {/* Theme toggle moves into the user menu on mobile to keep the bar minimal. */}
                {!isMobile && (
                    <Button variant="ghost" size="icon" onClick={toggleTheme} aria-label="Toggle theme">
                        {theme === 'dark' ? <Sun className="h-4 w-4"/> : <Moon className="h-4 w-4"/>}
                    </Button>
                )}

                {/* Non-modal while the tour holds it open, so the tour card stays clickable. */}
                <DropdownMenu open={menuOpen || tourMenu} onOpenChange={setMenuOpen} modal={!tourMenu}>
                    <DropdownMenuTrigger asChild>
                        <Button variant="ghost" className="h-8 gap-2 px-1.5 sm:px-2">
                            <Avatar className="h-7 w-7">
                                <AvatarFallback className="bg-primary/15 text-xs text-primary">
                                    {user ? initials(user.display_name || user.username) : <UserIcon className="h-4 w-4"/>}
                                </AvatarFallback>
                            </Avatar>
                            <span className="hidden text-sm font-medium lg:inline">{user?.display_name ?? user?.username}</span>
                        </Button>
                    </DropdownMenuTrigger>
                    {/* Hangs from the header: the offsets land it on the bottom border and the right edge (cancels px-2/sm:px-3). */}
                    <DropdownMenuContent align="end" sideOffset={7.5} collisionPadding={0}
                                         className="w-56 translate-x-2 rounded-t-none rounded-br-none border-r-0 sm:translate-x-3">
                        <DropdownMenuLabel className="flex flex-col gap-0.5">
                            <span>{user?.display_name}</span>
                            <span className="text-xs font-normal text-muted-foreground">
                @{user?.username}
                                {instance ? `:${instance}` : ''}
              </span>
                        </DropdownMenuLabel>
                        <DropdownMenuSeparator/>

                        {/* Mobile-only nav + theme toggle (hidden once the in-bar controls are visible). */}
                        <div className="md:hidden">
                            {items.map(({to, label, icon: Icon, tour}) => (
                                <DropdownMenuItem key={to} data-tour={tour} asChild>
                                    <AppLink to={to}>
                                        <Icon className="mr-2 h-4 w-4"/>
                                        {label}
                                    </AppLink>
                                </DropdownMenuItem>
                            ))}
                            <DropdownMenuSeparator/>
                            <DropdownMenuItem onClick={toggleTheme}>
                                {theme === 'dark' ? <Sun className="mr-2 h-4 w-4"/> : <Moon className="mr-2 h-4 w-4"/>}
                                {theme === 'dark' ? 'Light mode' : 'Dark mode'}
                            </DropdownMenuItem>
                            <DropdownMenuSeparator/>
                        </div>

                        <DropdownMenuItem asChild>
                            <AppLink to="/settings">
                                <Settings className="mr-2 h-4 w-4"/>
                                Settings
                            </AppLink>
                        </DropdownMenuItem>
                        <DropdownMenuItem onClick={startTour}>
                            <Compass className="mr-2 h-4 w-4"/>
                            Take the tour
                        </DropdownMenuItem>
                        <DropdownMenuItem onClick={() => setShortcutsOpen(true)}>
                            <Keyboard className="mr-2 h-4 w-4"/>
                            Keyboard shortcuts
                            <DropdownMenuShortcut>?</DropdownMenuShortcut>
                        </DropdownMenuItem>
                        <DropdownMenuItem onSelect={(e) => e.preventDefault()} onClick={() => setAdvanced(!advanced)}>
                            <SlidersHorizontal className="mr-2 h-4 w-4"/>
                            Advanced mode
                            <Switch checked={advanced} className="pointer-events-none ml-auto scale-75" tabIndex={-1}/>
                        </DropdownMenuItem>
                        {installMode && (
                            <DropdownMenuItem onClick={() => void install()}>
                                <Download className="mr-2 h-4 w-4"/>
                                Install app
                            </DropdownMenuItem>
                        )}
                        {user?.is_admin && (
                            <>
                                <DropdownMenuSeparator/>
                                <DropdownMenuItem asChild>
                                    <AppLink to="/admin">
                                        <Shield className="mr-2 h-4 w-4"/>
                                        Admin
                                    </AppLink>
                                </DropdownMenuItem>
                                {isResolver && (
                                    <DropdownMenuItem asChild>
                                        <AppLink to="/admin/resolver">
                                            <Network className="mr-2 h-4 w-4"/>
                                            Fleet dashboard
                                        </AppLink>
                                    </DropdownMenuItem>
                                )}
                            </>
                        )}
                        <DropdownMenuSeparator/>
                        <MenuLinkItems/>
                        <DropdownMenuItem onClick={() => setAboutOpen(true)}>
                            <Info className="mr-2 h-4 w-4"/>
                            About
                        </DropdownMenuItem>
                        <DropdownMenuItem onClick={handleLogout} className="text-destructive focus:text-destructive">
                            <LogOut className="mr-2 h-4 w-4"/>
                            Log out
                        </DropdownMenuItem>
                    </DropdownMenuContent>
                </DropdownMenu>
            </div>
            <ShortcutsDialog open={shortcutsOpen} onOpenChange={setShortcutsOpen}/>
            <AboutDialog open={aboutOpen} onOpenChange={setAboutOpen}/>
        </header>
    )
}
