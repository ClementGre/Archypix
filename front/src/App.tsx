import {QueryClient, QueryClientProvider} from '@tanstack/react-query'
import {BrowserRouter, Navigate, Route, Routes, useLocation} from 'react-router-dom'
import {ROUTER_BASENAME} from '@/lib/constants'
import {Toaster} from '@/components/ui/sonner'
import {TooltipProvider} from '@/components/ui/tooltip'
import {ProtectedRoute} from '@/components/layout/ProtectedRoute'
import {AppShell} from '@/components/layout/AppShell'
import LoginPage from '@/pages/LoginPage'
import RegisterPage from '@/pages/RegisterPage'
import SetupPage from '@/pages/SetupPage'
import GalleryPage from '@/pages/GalleryPage'
import TagsPage from '@/pages/TagsPage'
import TaggingPage from '@/pages/TaggingPage'
import ModelsPage from '@/pages/ModelsPage'
import ModelPage, {PeopleRedirect} from '@/pages/ModelPage'
import SharesPage from '@/pages/SharesPage'
import SettingsPage from '@/pages/SettingsPage'
import AdminPage from '@/pages/AdminPage'
import ResolverAdminPage from '@/pages/ResolverAdminPage'
import PublicSharePage from '@/pages/PublicSharePage'
import {UnlockCancelled} from '@/components/public/useUnlockSession'

const queryClient = new QueryClient({
    defaultOptions: {
        queries: {
            staleTime: 30_000,
            retry: (failures, e) => failures < 1 && !(e instanceof UnlockCancelled),
            refetchOnWindowFocus: false,
        },
    },
})

/** Old `/search` links: search is a gallery filter now (`q` / `sim` carry over). */
function SearchRedirect() {
    return <Navigate to={{pathname: '/', search: useLocation().search}} replace/>
}

export default function App() {
    return (
        <QueryClientProvider client={queryClient}>
            <TooltipProvider delayDuration={200}>
                <BrowserRouter basename={ROUTER_BASENAME}>
                    <Routes>
                    <Route path="/login" element={<LoginPage/>}/>
                    <Route path="/register" element={<RegisterPage/>}/>
                        {/* First administrator (feature 43 §5): the token in the fragment is the authorisation. */}
                        <Route path="/setup" element={<SetupPage/>}/>
                        {/* Fleet dashboard — resolver operator auth, independent of user login. */}
                        <Route path="/admin/resolver" element={<ResolverAdminPage/>}/>
                        {/* Public share (feature 27) — token-gated, no login required. */}
                        <Route path="/s/:globalDomain/:username/:token" element={<PublicSharePage/>}/>

                    {/* Authenticated app */}
                    <Route element={<ProtectedRoute/>}>
                        <Route element={<AppShell/>}>
                            <Route path="/" element={<GalleryPage/>}/>
                            <Route path="/search" element={<SearchRedirect/>}/>
                            <Route path="/tags" element={<TagsPage/>}/>
                            <Route path="/tagging" element={<TaggingPage/>}/>
                            <Route path="/tagging/:id" element={<TaggingPage/>}/>
                            <Route path="/models" element={<ModelsPage/>}/>
                            <Route path="/models/:id" element={<ModelPage/>}/>
                            <Route path="/people" element={<PeopleRedirect/>}/>
                            <Route path="/shares" element={<SharesPage/>}/>
                            <Route path="/settings" element={<SettingsPage/>}/>
                        </Route>
                    </Route>

                    {/* Admin-only */}
                    <Route element={<ProtectedRoute adminOnly/>}>
                        <Route element={<AppShell/>}>
                            <Route path="/admin" element={<AdminPage/>}/>
                        </Route>
                    </Route>

                    <Route path="*" element={<Navigate to="/" replace/>}/>
                    </Routes>
                </BrowserRouter>
                <Toaster richColors position="top-right"/>
            </TooltipProvider>
        </QueryClientProvider>
    )
}
