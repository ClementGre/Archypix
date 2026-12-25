import {KeyRound} from 'lucide-react'
import {Link} from 'react-router-dom'
import {Notice} from '@/components/common/Notice'

/** The server has no account yet: only its setup link creates one (feature 43 §5.3). */
export function SetupPendingNotice() {
    return (
        <Notice tone="warning" icon={KeyRound}>
            This server is not set up yet. Open the setup link from its logs, or{' '}
            <Link to="/setup" className="underline">paste it here</Link>.
        </Notice>
    )
}
