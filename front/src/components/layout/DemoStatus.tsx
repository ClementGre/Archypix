import {Loader2} from 'lucide-react'
import {useInstanceInfo} from '@/hooks/useInstanceInfo'
import {MENU_LINKS} from '@/lib/constants'
import {cn} from '@/lib/utils'
import {useAuthStore} from '@/stores/auth'

const CREDITS_URL = 'https://github.com/ClementGre/Archypix/blob/main/demo/fixture/ATTRIBUTION.md'

/** The status bar's demo notice while logged into a demo instance (feature 42 §8.3). */
export function DemoStatus({className}: { className?: string }) {
    const backendUrl = useAuthStore((s) => s.backendUrl)
    const demo = useInstanceInfo(backendUrl).data?.demo
    if (!demo) return null
    const refreshing = demo.status === 'seeding' || demo.status === 'processing'
    const link = 'transition-colors hover:text-foreground hover:underline'

    return (
        <div className={cn('items-center justify-center gap-3 whitespace-nowrap', className)}>
            <span className="flex items-center gap-1 font-medium text-foreground">
                {refreshing && <Loader2 className="h-3 w-3 animate-spin"/>}
                Demo · {refreshing ? 'refreshing…' : 'read-only'}
            </span>
            <a href={CREDITS_URL} target="_blank" rel="noreferrer" className={link}>Photo credits</a>
            {MENU_LINKS.map(({label, url}) => <a key={url} href={url} className={link}>{label}</a>)}
        </div>
    )
}
