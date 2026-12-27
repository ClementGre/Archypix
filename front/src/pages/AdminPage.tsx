import {useQueryClient} from '@tanstack/react-query'
import {Network, RefreshCw} from 'lucide-react'
import {AppLink} from '@/components/common/AppLink'
import {Button} from '@/components/ui/button'
import {AdminDashboard} from '@/components/admin/AdminDashboard'
import {useAuthStore} from "@/stores/auth.ts";

export default function AdminPage() {
    const queryClient = useQueryClient()
    const isResolver = useAuthStore((s) => s.isResolver)

    return (
        <div className="h-full overflow-y-auto p-6">
            <div className="mx-auto max-w-5xl space-y-6">
                <div className="flex items-center justify-between gap-3">
                    <h1 className="text-xl font-semibold">Admin</h1>
                    <div className="flex items-center gap-2">
                        {isResolver && <Button
                            asChild
                            variant="outline"
                            size="sm"
                            className="gap-1.5"
                            title="Fleet dashboard (resolver operator)"
                        >
                            <AppLink to="/admin/resolver">
                                <Network className="h-4 w-4"/>
                                Fleet
                            </AppLink>
                        </Button>}
                        <Button
                            variant="ghost"
                            size="icon"
                            title="Refresh (clear cache)"
                            aria-label="Refresh"
                            onClick={() => queryClient.invalidateQueries({queryKey: ['admin']})}
                        >
                            <RefreshCw className="h-4 w-4"/>
                        </Button>
                    </div>
                </div>
                {/* No provider needed — useAdminClient defaults to the user's apiClient (scope 'local'). */}
                <AdminDashboard urlTab/>
            </div>
        </div>
    )
}
