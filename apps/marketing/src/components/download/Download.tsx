import { useEffect, useRef, useState } from 'react'
import {
  ArrowDown,
  ArrowUpRight,
  Check,
  Download as DownloadIcon,
  LoaderCircle,
} from '@inlark/ui/icons'
import {
  buildById,
  downloadFor,
  fetchCurrentRelease,
  osNames,
  type Build,
  type BuildId,
  type Release,
} from '../../data/release'
import { detectPlatform, isMobile, recommend, type Recommendation } from '../../lib/platform'
import { Builds, formatSize } from './Builds'
import { useCopied } from './CodeBlock'
import { AppTile } from './icons'
import { Mobile } from './Mobile'
import { Steps } from './Steps'

type Phase =
  /** Before the platform is known. The server-rendered page is in this state. */
  | 'detecting'
  /** Waiting for GitHub to confirm the latest files before starting the download. */
  | 'preparing'
  | 'ready'
  | 'started'

/** Other builds worth offering right under the recommended one, in case the guess was wrong. */
const alternatives: Record<BuildId, BuildId[]> = {
  'mac-arm64': ['mac-x64'],
  'mac-x64': ['mac-arm64'],
  windows: [],
  appimage: ['deb', 'rpm', 'flatpak', 'nix'],
  deb: ['appimage', 'rpm', 'flatpak', 'nix'],
  rpm: ['appimage', 'deb', 'flatpak', 'nix'],
  flatpak: ['appimage', 'deb', 'rpm'],
  nix: ['nixos', 'appimage'],
  nixos: ['nix', 'appimage'],
}

const alternativeLabel: Record<BuildId, string> = {
  'mac-arm64': 'Apple silicon Mac?',
  'mac-x64': 'Intel Mac?',
  windows: 'Windows',
  appimage: 'AppImage',
  deb: '.deb',
  rpm: '.rpm',
  flatpak: 'Flatpak',
  nix: 'Nix',
  nixos: 'NixOS',
}

const released = (date: string) =>
  new Intl.DateTimeFormat('en', { dateStyle: 'medium', timeZone: 'UTC' }).format(new Date(date))

export function DownloadPage({ initial }: { initial: Release }) {
  const [release, setRelease] = useState(initial)
  const [phase, setPhase] = useState<Phase>('detecting')
  const [recommendation, setRecommendation] = useState<Recommendation | null>(null)
  const [selected, setSelected] = useState<BuildId | null>(null)
  const [mobileBuilds, setMobileBuilds] = useState(false)
  const started = useRef(false)
  const [copiedDigest, copyDigest] = useCopied()

  useEffect(() => {
    let cancelled = false
    const live = fetchCurrentRelease()

    live.then((latest) => !cancelled && latest && setRelease(latest))
    if (isMobile()) return

    detectPlatform().then(async (platform) => {
      if (cancelled) return
      const suggestion = recommend(platform)
      setRecommendation(suggestion)
      setSelected(suggestion?.build ?? null)
      if (!suggestion?.auto) return setPhase('ready')

      setPhase('preparing')
      const download = downloadFor((await live) ?? initial, buildById(suggestion.build))
      if (cancelled || started.current) return
      // Only files GitHub confirmed start by themselves. A guessed link could lead to a missing file.
      if (!download.confirmed) return setPhase('ready')
      started.current = true
      setPhase('started')
      window.location.assign(download.url)
    })
    return () => {
      cancelled = true
    }
  }, [initial])

  const build = selected ? buildById(selected) : null
  const download = build ? downloadFor(release, build) : null

  const choose = (next: Build, scroll = true) => {
    started.current = true
    setSelected(next.id)
    setRecommendation((current) => (current?.build === next.id ? current : null))
    setPhase(next.file && downloadFor(release, next).confirmed ? 'started' : 'ready')
    if (!scroll) return
    // A file downloads and its status sits at the top. Commands live in the steps below.
    requestAnimationFrame(() =>
      next.file
        ? window.scrollTo({ top: 0 })
        : document.getElementById('install')?.scrollIntoView(),
    )
  }

  const meta = [
    `Version ${release.version}`,
    release.publishedAt ? `released ${released(release.publishedAt)}` : null,
  ]
    .filter(Boolean)
    .join(', ')

  return (
    <>
      <div className="mobile-view">
        <Mobile />
        <div className="mx-auto mt-9 max-w-md px-6 text-center">
          <button
            type="button"
            onClick={() => {
              setMobileBuilds((open) => !open)
              setSelected(null)
            }}
            className="text-sm text-ink-3 underline decoration-ink-3/40 underline-offset-4 transition-colors hover:text-ink-2"
            aria-expanded={mobileBuilds}
          >
            {mobileBuilds ? 'Hide downloads' : 'Show the desktop downloads'}
          </button>
        </div>
        {mobileBuilds && (
          <div className="wrap mt-8">
            <Builds release={release} selected={selected} onChoose={(b) => choose(b, !b.file)} />
          </div>
        )}
      </div>

      <div className="desktop-view">
        <section className="download-hero">
          <div
            key={phase === 'detecting' ? 'pending' : 'resolved'}
            className={phase === 'detecting' ? 'pending' : ''}
          >
            <div className="scenery">
              <h1 className="rise">
                {build ? `inlark for ${osNames[build.os]}.` : 'Download inlark.'}
              </h1>
              <p className="rise" aria-live="polite">
                {phase === 'started'
                  ? 'Your download has started. Here’s how to install it.'
                  : build
                    ? 'Free and open source. Ready in a few steps.'
                    : 'Free and open source for Linux, Windows, and macOS. Choose the build for your computer.'}
              </p>
            </div>

            {download && (
              <div className="package rise">
                <div className="glass-frame">
                  <div className="package-info">
                    <AppTile size={52} />
                    <div className="min-w-0 flex-1 text-left">
                      <p className="font-semibold tracking-tight text-ink [overflow-wrap:anywhere]">
                        {download.file ?? `Install with ${download.build.label}`}
                      </p>
                      <p className="mt-1 text-sm text-ink-3">
                        {download.build.file ? download.build.label : download.build.detail}
                        {download.size ? ' · ' + formatSize(download.size) : ''} · v
                        {release.version}
                      </p>
                    </div>
                    <HeroAction
                      phase={phase}
                      download={download}
                      onDownload={() => choose(download.build, false)}
                    />
                  </div>
                </div>
                <div className="mt-5 flex flex-wrap items-center justify-center gap-x-5 gap-y-3 text-[0.9375rem] text-ink-3">
                  {phase === 'started' && download.file && (
                    <a
                      href={download.url}
                      className="transition-colors hover:text-ink"
                      onClick={() => choose(download.build, false)}
                    >
                      Didn’t start?{' '}
                      <span className="text-ink-2 underline decoration-ink-3/50 underline-offset-4">
                        Try again
                      </span>
                    </a>
                  )}
                  {alternatives[download.build.id].map((id) => {
                    const other = buildById(id)
                    const link = downloadFor(release, other)
                    const label = alternativeLabel[id]
                    const mac = download.build.os === 'mac'
                    return other.file ? (
                      <a
                        key={id}
                        href={link.url}
                        onClick={() => choose(other, false)}
                        className="transition-colors hover:text-ink"
                      >
                        {mac ? (
                          <>
                            {label}{' '}
                            <span className="text-ink-2 underline decoration-ink-3/50 underline-offset-4">
                              Get the {other.label} build
                            </span>
                          </>
                        ) : (
                          <span className="text-ink-2 underline decoration-ink-3/50 underline-offset-4">
                            {label}
                          </span>
                        )}
                      </a>
                    ) : (
                      <button
                        key={id}
                        type="button"
                        onClick={() => choose(other, false)}
                        className="text-ink-2 underline decoration-ink-3/50 underline-offset-4 transition-colors hover:text-ink"
                      >
                        {label}
                      </button>
                    )
                  })}
                  <a
                    href="#all"
                    className="flex items-center gap-1 transition-colors hover:text-ink"
                  >
                    All downloads <ArrowDown size={13} />
                  </a>
                </div>
                {recommendation?.build === download.build.id && recommendation.note && (
                  <p className="mt-4 text-sm text-ink-3">{recommendation.note}</p>
                )}
                {download.digest && (
                  <button
                    type="button"
                    onClick={() => copyDigest(download.digest!)}
                    className="mt-4 text-[0.825rem] text-ink-3 underline-offset-4 hover:underline transition-colors hover:text-ink-2"
                    title={download.digest}
                  >
                    {copiedDigest ? 'SHA-256 copied' : 'Copy SHA-256 checksum'}
                  </button>
                )}
              </div>
            )}
          </div>
        </section>
      </div>

      {download && phase !== 'detecting' && (
        <section id="install" className="wrap download-section">
          <Steps key={download.build.id} download={download} />
        </section>
      )}

      <section id="all" className="wrap desktop-view download-section">
        <div className="download-heading">
          <h2>All downloads.</h2>
          <div className="flex flex-wrap items-center gap-x-5 gap-y-1 text-sm text-ink-3">
            {meta}
            <a
              href={release.url}
              className="flex items-center gap-1.5 text-sm text-ink-2 transition-colors hover:text-ink"
            >
              Release notes <ArrowUpRight size={14} />
            </a>
          </div>
        </div>
        <div className="mt-10">
          <Builds release={release} selected={selected} onChoose={(b) => choose(b)} />
        </div>
      </section>
    </>
  )
}

function HeroAction({
  phase,
  download,
  onDownload,
}: {
  phase: Phase
  download: ReturnType<typeof downloadFor>
  onDownload: () => void
}) {
  if (!download.build.file)
    return (
      <a href="#install" className="action shrink-0">
        See steps <ArrowDown size={15} />
      </a>
    )
  if (phase === 'preparing')
    return (
      <span className="flex h-10 shrink-0 items-center gap-2 px-2 text-sm text-ink-2">
        <LoaderCircle size={16} className="animate-spin" /> Starting
      </span>
    )
  if (phase === 'started')
    return (
      <span className="flex h-10 shrink-0 items-center gap-2 rounded-full bg-leaf/10 px-4 text-sm font-medium text-leaf">
        <Check size={16} /> Downloading
      </span>
    )
  return (
    <a href={download.url} onClick={onDownload} className="action shrink-0">
      <DownloadIcon size={16} /> Download
    </a>
  )
}
