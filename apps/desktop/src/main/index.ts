import { openCryptoWorker } from './crypto-open'
import {
  app,
  dialog,
  BrowserWindow,
  ipcMain,
  protocol,
  net,
  Tray,
  Menu,
  nativeImage,
  nativeTheme,
  powerMonitor,
  shell,
} from 'electron'
import { homedir } from 'node:os'
import { StartupManager, startInTray, startupArgument } from './startup'
import { requestBackground } from './startup-portal'
import { join, resolve, sep } from 'node:path'
import { pathToFileURL, fileURLToPath } from 'node:url'
import { friendlyError, ipcSchemas, type AppEvent, type Settings } from '@inlark/core'
import { JsonStore, preferSecretService } from './storage'
import { MailService } from './service'
import { imapProviders } from './imap-accounts'
import { MicrosoftAuth } from './microsoft-auth'
import { openWorkerIndex } from './imap-index/open'
import { discover } from './discovery-transport'
import { SenderAvatarResolver } from './sender-avatar'
import { UpdateManager } from './updates'
import { configureAppIdentity } from './app-identity'
import { allowPermission, appOrigin } from './permissions'

const here = fileURLToPath(new URL('.', import.meta.url))
protocol.registerSchemesAsPrivileged([
  {
    scheme: 'inlark',
    privileges: {
      standard: true,
      secure: true,
      supportFetchAPI: true,
      stream: true,
      corsEnabled: true,
    },
  },
])
configureAppIdentity(app)
preferSecretService(app.commandLine)
if (process.platform === 'linux' && process.env.FLATPAK_ID)
  app.setDesktopName(process.env.FLATPAK_ID + '.desktop')
let window: BrowserWindow | null = null,
  tray: Tray | null = null,
  quitting = false
let unreadCount = 0,
  rendererReady = false
// Keep the current window's mode while a saved preference waits for the next restart.
let windowUsesSystemTitleBar = false
let restartQueued = false
let hideInitialWindow = false
let startupReady: Promise<void> = Promise.resolve()
let startup: StartupManager
let service: MailService
const updates = new UpdateManager((status) => send({ type: 'update', status }))
const pendingEvents: AppEvent[] = []
const demo = process.argv.includes('--demo')
const demoAvatars = demo ? new SenderAvatarResolver() : null
const smoke = process.argv.includes('--smoke-test')
if (smoke && !process.env.INLARK_DATA_DIR)
  throw new Error('Smoke tests require a separate INLARK_DATA_DIR.')
const devURL = process.env.ELECTRON_RENDERER_URL
function send(event: AppEvent) {
  if (event.type === 'open' || event.type === 'mailto') show()
  if (window && rendererReady) window.webContents.send('mail:event', event)
  else if (event.type === 'open' || event.type === 'mailto') pendingEvents.push(event)
  if (event.type === 'unread' && tray) {
    unreadCount = event.count
    tray.setImage(trayImage(unreadCount > 0))
    tray.setToolTip('inlark · ' + unreadCount + ' unread messages')
    tray.setTitle(unreadCount ? String(unreadCount) : '')
  }
  if (event.type === 'accounts' && tray) {
    const connected = event.accounts.filter((a) => a.status === 'connected').length
    tray.setToolTip(
      'inlark · ' +
        unreadCount +
        ' unread · ' +
        connected +
        '/' +
        event.accounts.length +
        ' accounts connected',
    )
  }
}
function show() {
  hideInitialWindow = false
  if (!window) createWindow()
  window?.show()
  window?.focus()
}
let checkingFromTray = false
async function checkFromTray() {
  if (checkingFromTray) return
  checkingFromTray = true
  try {
    await service.syncMail()
    send({ type: 'changed' })
  } catch (error) {
    // The window may be hidden or closed when the user checks from the tray.
    await dialog.showMessageBox({
      type: 'warning',
      message: 'Couldn’t check for new mail',
      detail: friendlyError(error),
    })
  } finally {
    checkingFromTray = false
  }
}
function trusted(event: Electron.IpcMainInvokeEvent): boolean {
  const frame = event.senderFrame
  if (!window || event.sender !== window.webContents || frame !== window.webContents.mainFrame)
    return false
  try {
    return frame?.origin === appOrigin(devURL)
  } catch {
    return false
  }
}
// inlark draws its own title bar and keeps the native window controls on it. These match
// --sidebar and --secondary in packages/ui/src/styles.css so the controls blend in.
const titleBarHeight = 36
const titleBarColors = {
  dark: { color: '#111112', symbolColor: '#b7b7bd' },
  light: { color: '#f7f8fa', symbolColor: '#5d6068' },
}
const themeColors = () => titleBarColors[nativeTheme.shouldUseDarkColors ? 'dark' : 'light']
function followTheme() {
  if (!window) return
  const colors = themeColors()
  window.setBackgroundColor(colors.color)
  // macOS styles its traffic lights from the window appearance, which follows themeSource.
  if (!windowUsesSystemTitleBar && process.platform !== 'darwin')
    window.setTitleBarOverlay({ height: titleBarHeight, ...colors })
}
function createWindow() {
  rendererReady = false
  windowUsesSystemTitleBar = service.settings.systemTitleBar === true
  window = new BrowserWindow({
    width: 1380,
    height: 900,
    minWidth: 900,
    minHeight: 620,
    show: false,
    icon: join(here, '../../resources/icon.png'),
    backgroundColor: themeColors().color,
    title: 'inlark',
    titleBarStyle: windowUsesSystemTitleBar ? 'default' : 'hidden',
    // Also centers the macOS traffic lights in the title bar and reports its size to the page.
    titleBarOverlay: windowUsesSystemTitleBar
      ? false
      : { height: titleBarHeight, ...themeColors() },
    webPreferences: {
      preload: join(here, '../preload/index.cjs'),
      contextIsolation: true,
      sandbox: true,
      nodeIntegration: false,
      webSecurity: true,
      spellcheck: true,
    },
  })
  window.on('ready-to-show', () => {
    if (!smoke && !hideInitialWindow) window?.show()
  })
  window.on('close', (event) => {
    if (!quitting && service?.settings.closeToTray && tray) {
      event.preventDefault()
      window?.hide()
    }
  })
  window.on('closed', () => {
    window = null
  })
  window.webContents.setWindowOpenHandler(({ url }) => {
    void service.openExternal(url).catch(() => {})
    return { action: 'deny' }
  })
  // Vite reloads the page after some edits; keep those reloads in the app window.
  const isDevReload = (event: { url: string; isMainFrame: boolean }) =>
    !!devURL && event.isMainFrame && new URL(event.url).origin === new URL(devURL).origin
  window.webContents.on('will-navigate', (event) => {
    if (!isDevReload(event)) event.preventDefault()
  })
  window.webContents.on('will-frame-navigate', (event) => {
    if (isDevReload(event)) return
    event.preventDefault()
    if (/^https?:|^mailto:/.test(event.url)) void service.openExternal(event.url).catch(() => {})
  })
  window.webContents.session.setPermissionRequestHandler((wc, permission, callback, details) =>
    callback(wc === window?.webContents && allowPermission(permission, details, devURL)),
  )
  window.webContents.session.setPermissionCheckHandler(
    (wc, permission, _origin, details) =>
      wc === window?.webContents && allowPermission(permission, details, devURL),
  )
  window.webContents.on('did-finish-load', () => {
    if (smoke)
      void window!.webContents
        .executeJavaScript(
          'window.mail.bootstrap().then(value => ({ accounts: value.accounts.length, version: value.version, secureStorage: value.secureStorage }))',
        )
        .then(async (result) => {
          // The IMAP index runs SQLite in a worker thread; prove both start in this build.
          const index = openWorkerIndex(
            join(app.getPath('userData'), 'smoke-index', 'metadata.sqlite'),
          )
          await index.syncMailboxes('smoke', [])
          await index.close()
          console.log(
            'Native IPC smoke test passed:',
            JSON.stringify({ ...result, index: 'sqlite-worker' }),
          )
          quitting = true
          app.exit(0)
        })
        .catch(() => {
          console.error('Native IPC smoke test failed.')
          quitting = true
          app.exit(1)
        })
  })
  if (devURL) void window.loadURL(devURL + (demo ? '?demo=1' : ''))
  else void window.loadURL('inlark://mail/index.html' + (demo ? '?demo=1' : ''))
}
function trayImage(unread = false) {
  return nativeImage.createFromPath(
    join(here, unread ? '../../resources/tray-unread.png' : '../../resources/tray.png'),
  )
}
function mailtoFromArgs(args: string[]) {
  const url = args.find((a) => a.startsWith('mailto:'))
  if (url) send({ type: 'mailto', url })
}
const lock = app.requestSingleInstanceLock()
if (!lock) app.quit()
else {
  app.on('second-instance', (_event, args) => {
    if (!args.includes(startupArgument) || args.some((arg) => /^mailto:/i.test(arg))) show()
    mailtoFromArgs(args)
  })
  app.on('open-url', (event, url) => {
    event.preventDefault()
    send({ type: 'mailto', url })
  })
  app
    .whenReady()
    .then(async () => {
      // Rebuild the standard macOS menu with the display name now that credential storage
      // has initialized with its legacy identity.
      if (process.platform === 'darwin')
        Menu.setApplicationMenu(
          Menu.buildFromTemplate([
            { role: 'appMenu' },
            { role: 'fileMenu' },
            { role: 'editMenu' },
            // The default View menu reserves Cmd+R for reloading the window. Let the
            // renderer handle it like F5 so the user's refresh bindings always apply.
            {
              label: 'View',
              submenu: [
                { role: 'forceReload' },
                { role: 'toggleDevTools' },
                { type: 'separator' },
                { role: 'resetZoom' },
                { role: 'zoomIn' },
                { role: 'zoomOut' },
                { type: 'separator' },
                { role: 'togglefullscreen' },
              ],
            },
            { role: 'windowMenu' },
          ]),
        )
      // Remove the in-window menu entirely so Alt cannot reveal it in either title bar mode.
      else Menu.setApplicationMenu(null)
      const rendererRoot = resolve(here, '../renderer')
      protocol.handle('inlark', (request) => {
        const url = new URL(request.url)
        if (url.hostname !== 'mail') return new Response('Not found', { status: 404 })
        let path: string
        try {
          path = resolve(
            rendererRoot,
            '.' + decodeURIComponent(url.pathname === '/' ? '/index.html' : url.pathname),
          )
        } catch {
          return new Response('Bad request', { status: 400 })
        }
        if (!path.startsWith(rendererRoot + sep)) return new Response('Not found', { status: 404 })
        return net.fetch(pathToFileURL(path).toString())
      })
      // Chromium's network stack, so requests to Microsoft follow the system's proxy and
      // certificate settings. They carry no cookies.
      const microsoftFetch = ((input: RequestInfo | URL, init?: RequestInit) =>
        net.fetch(String(input), { ...init, credentials: 'omit' })) as typeof fetch
      service = new MailService(new JsonStore(join(app.getPath('userData'), 'mail')), send, {
        providers: imapProviders,
        crypto: openCryptoWorker,
        discover,
        fetch: microsoftFetch,
        microsoft: new MicrosoftAuth({
          open: (url) => shell.openExternal(url),
          fetch: microsoftFetch,
          // Lets a fork or a test build use its own registration with Microsoft.
          clientId: process.env.INLARK_MICROSOFT_CLIENT_ID,
          // The sign-in finished in the browser, so bring inlark back to the front.
          onReturn: show,
        }),
      })
      await service.init()
      startup = new StartupManager({
        app,
        store: new JsonStore(join(app.getPath('userData'), 'mail')),
        platform: process.platform,
        env: process.env,
        execPath: process.execPath,
        home: homedir(),
        disabled: demo || smoke,
        installed: app.isPackaged || app.getAppPath().startsWith('/nix/store/'),
        requestBackground,
        askMac: async () => {
          const result = await dialog.showMessageBox(window!, {
            type: 'question',
            title: 'Open inlark when you sign in?',
            message: 'Get new email notifications as soon as you sign in.',
            detail:
              'inlark will start quietly in the tray. You can change this in Settings. macOS may ask you to allow inlark in System Settings → General → Login Items.',
            buttons: ['Enable startup', 'Not now'],
            defaultId: 0,
            cancelId: 1,
            noLink: true,
          })
          return result.response === 0
        },
      })
      await startup.load()
      // Native surfaces such as the window controls and menus follow inlark's theme setting.
      nativeTheme.themeSource = service.settings.theme
      nativeTheme.on('updated', followTheme)
      const handlers: Record<keyof typeof ipcSchemas, (...args: any[]) => unknown> = {
        startupStatus: async () => {
          await startupReady
          return startup.status()
        },
        setStartup: async (preferences) => {
          await startupReady
          return startup.set(preferences)
        },
        ready: () => {
          rendererReady = true
          for (const event of pendingEvents.splice(0)) window?.webContents.send('mail:event', event)
        },
        encryptionStatus: service.encryptionStatus,
        setupEncryption: service.setupEncryption,
        setEncryptionPreference: service.setEncryptionPreference,
        exportEncryptionKey: service.exportEncryptionKey,
        revokeEncryptionKey: service.revokeEncryptionKey,
        postponeEncryptionBackup: service.postponeEncryptionBackup,
        discoverEncryptionKeys: service.discoverEncryptionKeys,
        acceptEncryptionKey: service.acceptEncryptionKey,
        encryptionReadiness: service.encryptionReadiness,
        unlockEncryption: service.unlockEncryption,
        lockEncryption: service.lockEncryption,
        transferEncryption: service.transferEncryption,
        bootstrap: service.bootstrap,
        updateStatus: updates.getStatus,
        discover: service.discover,
        startMicrosoftSignIn: service.startMicrosoftSignIn,
        finishMicrosoftSignIn: service.finishMicrosoftSignIn,
        cancelMicrosoftSignIn: service.cancelMicrosoftSignIn,
        testConnection: service.testConnection,
        connect: service.connect,
        connectionSettings: service.connectionSettings,
        folderMappings: service.folderMappings,
        setFolderMappings: service.setFolderMappings,
        disconnect: service.disconnect,
        reconnect: service.reconnect,
        updateAccount: service.updateAccount,
        updateAccountDetails: service.updateAccountDetails,
        setAliases: service.setAliases,
        syncMail: service.syncMail,
        mailboxes: service.mailboxes,
        identities: service.identities,
        query: service.query,
        conversation: service.conversation,
        mutate: service.mutate,
        mutateAll: service.mutateAll,
        undo: service.undo,
        folder: service.folder,
        drafts: service.drafts,
        resumeDraft: service.resumeDraft,
        stageRemoteAttachments: service.stageRemoteAttachments,
        saveDraft: service.saveDraft,
        syncDraft: service.syncDraft,
        deleteDraft: service.deleteDraft,
        deleteServerDraft: service.deleteServerDraft,
        send: service.send,
        holdSend: service.holdSend,
        heldSends: service.heldSends,
        cancelSend: service.cancelSend,
        sendNow: service.sendNow,
        reconcile: service.reconcile,
        submissions: service.submissions,
        retrySentCopy: service.retrySentCopy,
        recoverRejected: service.recoverRejected,
        replaceUncertain: service.replaceUncertain,
        dismissSubmission: service.dismissSubmission,
        stageAttachments: service.stageAttachments,
        attachment: service.attachment,
        inlineImage: service.inlineImage,
        remoteImage: service.remoteImage,
        senderAvatar: demoAvatars
          ? (email: string) => demoAvatars.get(email)
          : service.senderAvatar,
        unsubscribe: service.unsubscribe,
        openExternal: service.openExternal,
        settings: async (settings: Settings) => {
          const saved = await service.setSettings(settings)
          nativeTheme.themeSource = saved.theme
          followTheme()
          return saved
        },
        restart: async () => {
          if (restartQueued) return
          app.relaunch()
          restartQueued = true
          // Reply to the renderer before quitting through the normal cleanup and tray path.
          setImmediate(() => app.quit())
        },
        diagnostics: service.diagnostics,
      }
      for (const [name, schema] of Object.entries(ipcSchemas))
        ipcMain.handle('mail:' + name, async (event, ...args: unknown[]) => {
          if (!trusted(event)) throw new Error('Untrusted application frame.')
          const parsed = schema.safeParse(args)
          if (!parsed.success) throw new Error('Invalid input. Check the fields and try again.')
          return handlers[name as keyof typeof ipcSchemas](...parsed.data)
        })
      try {
        tray = new Tray(trayImage())
        tray.setToolTip('inlark')
        tray.setContextMenu(
          Menu.buildFromTemplate([
            { label: 'Open inlark', click: show },
            { label: 'Check for new mail', click: checkFromTray },
            { type: 'separator' },
            {
              label: 'Quit',
              click: () => {
                quitting = true
                app.quit()
              },
            },
          ]),
        )
        tray.on('click', show)
      } catch {
        tray = null
      }
      hideInitialWindow = startInTray({
        automatic: startup.wasOpenedAtLogin(process.argv),
        startMinimized: startup.startMinimized,
        trayAvailable: tray !== null,
        hasMailto: process.argv.some((arg) => /^mailto:/i.test(arg)),
      })
      createWindow()
      // Let the window appear before any first-run consent dialog. Development, demo,
      // and smoke runs never register with the host OS.
      startupReady = new Promise<void>((resolve) => window!.once('ready-to-show', () => resolve()))
        .then(() => startup.initialize())
        .catch(() => {
          /* Settings can retry without preventing mail from opening. */
        })
      powerMonitor.on('resume', () => void service.refresh())
      if (!demo && !smoke) updates.start()
      app.on('activate', () => {
        if (!hideInitialWindow || rendererReady) show()
      })
      mailtoFromArgs(process.argv)
      // The packaged desktop entry lets the user choose inlark as their mailto handler.
    })
    .catch((error) => {
      // Avoid dumping potentially private protocol data into application logs.
      console.error(
        'inlark failed to start:',
        error instanceof Error ? error.message : 'unknown error',
      )
      app.quit()
    })
}
let flushingSends = false
app.on('before-quit', (event) => {
  quitting = true
  // Quitting doesn't take back a send: messages still in their undo window go now.
  if (service?.hasHeldSends()) {
    event.preventDefault()
    if (flushingSends) return
    flushingSends = true
    window?.hide()
    void service.flushHeldSends().finally(() => app.quit())
    return
  }
  service?.dispose()
})
app.on('window-all-closed', () => {
  if (!tray || !service?.settings.closeToTray) app.quit()
})
