import {useState} from 'react'
import {toast} from 'sonner'
import {apiErrorMessage} from '@/api/client'
import {downloadOriginal} from '@/api/pictures'

/** Download an original under its filename, saying so when it fails. */
export function useDownload(via: (id: string, filename: string | null) => Promise<void> = downloadOriginal) {
    const [downloading, setDownloading] = useState(false)
    const download = async (id: string, filename: string | null) => {
        setDownloading(true)
        try {
            await via(id, filename)
        } catch (e) {
            toast.error('Could not download', {description: apiErrorMessage(e)})
        } finally {
            setDownloading(false)
        }
    }
    return {downloading, download}
}
