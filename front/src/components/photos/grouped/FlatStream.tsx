// One flat, paged card run registered as a single section — the hierarchy browse and a model's
// member grid (feature 40 §16), so selection, the lightbox and paging stay on one code path.

import {type ReactNode, useEffect, useMemo, useRef} from 'react'
import {useSearchParams} from 'react-router-dom'
import {AlertCircle, ImageOff, Loader2} from 'lucide-react'
import {apiErrorMessage} from '@/api/client'
import type {PictureListItem} from '@/lib/types'
import {useGroupedGrid, useRegisterSection} from './GroupedGridContext'
import {PhotoCards, useGridVariant} from './PhotoCards'
import {Lightbox} from '../Lightbox'

/** The slice of an infinite query the stream reads. */
export interface PagedPictures {
    data?: { pages: { items: PictureListItem[] }[] }
    fetchNextPage: () => unknown
    hasNextPage: boolean
    isFetchingNextPage: boolean
    isPending: boolean
    isError: boolean
    error: unknown
}

export function FlatStream({sectionKey, query: q, empty}: {
    sectionKey: string
    query: PagedPictures
    empty: ReactNode
}) {
    const items = useMemo(() => {
        const flat = q.data?.pages.flatMap((p) => p.items) ?? []
        const seen = new Set<string>()
        return flat.filter((it) => (seen.has(it.id) ? false : (seen.add(it.id), true)))
    }, [q.data])

    useRegisterSection(sectionKey, {
        order: [0],
        items,
        fetchNextPage: q.fetchNextPage,
        hasNextPage: !!q.hasNextPage,
    })

    const sentinel = useRef<HTMLDivElement>(null)
    useEffect(() => {
        const el = sentinel.current
        if (!el) return
        const io = new IntersectionObserver((entries) => {
            if (entries[0]?.isIntersecting && q.hasNextPage && !q.isFetchingNextPage) q.fetchNextPage()
        })
        io.observe(el)
        return () => io.disconnect()
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [q.hasNextPage, q.isFetchingNextPage])

    if (q.isError) {
        return (
            <div className="flex h-full flex-col items-center justify-center gap-2 p-6 text-center text-sm text-muted-foreground">
                <AlertCircle className="h-8 w-8"/>
                <p>Could not load photos.</p>
                <p className="text-xs">{apiErrorMessage(q.error)}</p>
            </div>
        )
    }
    if (!q.isPending && !items.length) {
        return (
            <div className="flex h-full flex-col items-center justify-center gap-2 p-6 text-center text-sm text-muted-foreground">
                <ImageOff className="h-8 w-8"/>
                <p>{empty}</p>
            </div>
        )
    }

    return (
        <>
            <ul className="m-0 flex list-none flex-wrap content-start gap-1.5 p-0 select-none">
                <PhotoCards items={items} sourceTag={null}/>
                <li aria-hidden className="h-0" style={{flexGrow: 1e7, flexBasis: 0}}/>
            </ul>
            <div ref={sentinel} className="flex h-12 items-center justify-center">
                {q.isFetchingNextPage && <Loader2 className="h-5 w-5 animate-spin text-muted-foreground"/>}
            </div>
        </>
    )
}

/** The viewer over the provider's flattened order, paging the section it stands in (§8). */
export function GridLightbox() {
    const [sp] = useSearchParams()
    const {items, loadMore} = useGroupedGrid()
    const variant = useGridVariant()
    const viewId = sp.get('view')
    return <Lightbox items={items} gridVariant={variant} loadMore={() => loadMore(viewId)}/>
}
