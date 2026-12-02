import {Link, NavLink, useLocation, useNavigate} from 'react-router-dom'
import {useQueryClient} from '@tanstack/react-query'
import {Boxes, Images, LogOut, Moon, Network, PanelLeft, PanelRight, RefreshCw, Search, Shield, Sun, Upload, User as UserIcon, Users, Wand2,} from 'lucide-react'
import {Button} from '@/components/ui/button'
import {Avatar, AvatarFallback} from '@/components/ui/avatar'
import {
    DropdownMenu,
    DropdownMenuContent,
    DropdownMenuItem,
    DropdownMenuLabel,
    DropdownMenuSeparator,
    DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import {Logo} from '@/components/common/Logo'
import {useAuthStore} from '@/stores/auth'
import {useThemeStore} from '@/stores/theme'
import {useUIStore} from '@/stores/ui'
import {useUploadStore} from '@/stores/upload'
import {useUnsavedChanges} from '@/stores/unsavedChanges'
import {useIsMobile} from '@/hooks/useMediaQuery'
import {useFacesEnabled} from '@/hooks/useGrouping'
import {isGalleryPath} from '@/hooks/useGalleryParams'
import {logout} from '@/api/auth'
import {ShowAllChip} from '@/components/photos/SensitiveVeil'
import {cn} from '@/lib/utils'

interface NavItem {
    to: string
    label: string
    icon: typeof Images
    end?: boolean
    adminOnly?: boolean
    /** Shown only while the user's faces are on (feature 40 §17). */
    faces?: boolean
}

const NAV: NavItem[] = [
    {to: '/', label: 'Gallery', icon: Images, end: true},
    {to: '/search', label: 'Search', icon: Search},
    {to: '/tagging', label: 'Tagging services', icon: Wand2},
    {to: '/models', label: 'Models', icon: Boxes},
    {to: '/people', label: 'People', icon: Users, faces: true},
]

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
    // Leaving the page goes through the unsaved-changes guard of an open editor.
    const go = (to: string) => useUnsavedChanges.getState().guard(() => navigate(to))
    const guardLink = (to: string) => (e: React.MouseEvent) => {
        if (!useUnsavedChanges.getState().save) return
        e.preventDefault()
        go(to)
    }

    // Manual catch-all refresh — for the residual cases proper invalidation can't cover
    // (asynchronous pipeline re-tagging / federated share delivery that lands after the settle pass).
    const refreshAll = () =>
        ['pictures', 'tags', 'tagging', 'shares', 'hierarchies', 'storage'].forEach((key) =>
            queryClient.invalidateQueries({queryKey: [key]}),
        )

    const faces = useFacesEnabled()
    const items = NAV.filter((n) => (!n.adminOnly || user?.is_admin) && (!n.faces || faces))

    // On mobile the toggles drive the overlay drawers; on desktop the docked panels.
    const onToggleLeft = () => (isMobile ? toggleMobileDrawer('left') : toggleLeft())
    const onToggleRight = () => (isMobile ? toggleMobileDrawer('right') : toggleRight())
    const leftActive = isMobile ? mobileDrawer === 'left' : leftSidebarOpen
    const rightActive = isMobile ? mobileDrawer === 'right' : rightSidebarOpen

    const handleLogout = async () => {
        await logout()
        // Drop every cached query so the next session never sees the previous user's data.
        queryClient.clear()
        navigate('/login', {replace: true})
    }

    return (
        <header className="sticky top-0 z-10 flex h-topbar shrink-0 items-center gap-1 border-b border-border bg-background px-2 sm:px-3">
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

            <Link to="/" aria-label="Archypix home" className="shrink-0" onClick={guardLink('/')}>
                <Logo/>
            </Link>

            {/* Primary nav — collapses into the user menu on mobile. */}
            <nav className="ml-1 hidden items-center gap-0.5 md:flex">
                {items.map(({to, label, icon: Icon, end}) => (
                    <NavLink
                        key={to}
                        to={to}
                        end={end}
                        onClick={guardLink(to)}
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
                    </NavLink>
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

                <DropdownMenu>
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
                    <DropdownMenuContent align="end" className="w-56">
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
                            {items.map(({to, label, icon: Icon}) => (
                                <DropdownMenuItem key={to} onClick={() => go(to)}>
                                    <Icon className="mr-2 h-4 w-4"/>
                                    {label}
                                </DropdownMenuItem>
                            ))}
                            <DropdownMenuSeparator/>
                            <DropdownMenuItem onClick={toggleTheme}>
                                {theme === 'dark' ? <Sun className="mr-2 h-4 w-4"/> : <Moon className="mr-2 h-4 w-4"/>}
                                {theme === 'dark' ? 'Light mode' : 'Dark mode'}
                            </DropdownMenuItem>
                            <DropdownMenuSeparator/>
                        </div>

                        <DropdownMenuItem onClick={() => go('/settings')}>
                            <UserIcon className="mr-2 h-4 w-4"/>
                            Profile
                        </DropdownMenuItem>
                        {user?.is_admin && (
                            <>
                                <DropdownMenuItem onClick={() => go('/admin')}>
                                    <Shield className="mr-2 h-4 w-4"/>
                                    Admin
                                </DropdownMenuItem>
                                {isResolver && (
                                    <DropdownMenuItem onClick={() => go('/admin/resolver')}>
                                        <Network className="mr-2 h-4 w-4"/>
                                        Fleet dashboard
                                    </DropdownMenuItem>
                                )}
                            </>
                        )}
                        <DropdownMenuSeparator/>
                        <DropdownMenuItem onClick={handleLogout} className="text-destructive focus:text-destructive">
                            <LogOut className="mr-2 h-4 w-4"/>
                            Log out
                        </DropdownMenuItem>
                    </DropdownMenuContent>
                </DropdownMenu>
            </div>
        </header>
    )
}
