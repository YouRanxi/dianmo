package rs.mdrs.app;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.os.Build;
import android.os.IBinder;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.RandomAccessFile;
import java.net.HttpURLConnection;
import java.net.URL;
import java.security.MessageDigest;
import java.util.ArrayList;
import java.util.Collections;
import java.util.Comparator;
import java.util.List;
import java.util.Locale;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicLong;
import java.util.concurrent.atomic.AtomicReference;

/**
 * Foreground service that probes mirrors in parallel, downloads release APKs
 * via segmented HTTP Range streams with slow-speed fallback, verifies SHA-256,
 * and shows live progress & completion actions in the Android notification bar.
 */
public class UpdateDownloadService extends Service {
    public static final String ACTION_START = "rs.mdrs.app.action.START_UPDATE_DOWNLOAD";
    public static final String ACTION_CANCEL = "rs.mdrs.app.action.CANCEL_UPDATE_DOWNLOAD";
    public static final String EXTRA_URLS = "urls";
    public static final String EXTRA_NAME = "name";
    public static final String EXTRA_VERSION = "version";
    public static final String EXTRA_SHA256 = "sha256";

    public static final String CHANNEL_PROGRESS = "dianmo_update_progress";
    public static final String CHANNEL_DONE = "dianmo_update_done";
    public static final int NOTIF_PROGRESS_ID = 2001;
    public static final int NOTIF_DONE_ID = 2002;

    static final String[] UPDATE_MIRRORS = {
            "https://gh-proxy.com/", "https://ghfast.top/", "https://ghproxy.net/"
    };

    /// Optional CNB.cool mirror repository (`group/repo`) for Tencent Cloud CDN
    /// mainland China downloads. Set to e.g. `"YouRanxi/dianmo"` once the public
    /// CNB mirror repo is created (keep in sync with crates/mdrs/src/version.rs).
    static final String CNB_REPO = "";

    static final String[] UPDATE_HOSTS = {
            "github.com", "objects.githubusercontent.com",
            "github-releases.githubusercontent.com",
            "gh-proxy.com", "ghfast.top", "ghproxy.net",
            "cnb.cool", "cnb.build", "myqcloud.com", "cdn-go.cn"
    };

    public interface Listener {
        void onProgress(long done, long total, long speedBps, String route);
        void onComplete(File apk, String version);
        void onError(String msg);
        void onCancelled();
    }

    private static final String REPO = "YouRanxi/dianmo";
    private static final String RELEASE_DOWNLOAD_PATH_PREFIX = "/" + REPO + "/releases/download/";

    private static final Object STATE_LOCK = new Object();
    private static volatile Listener listener;
    private static boolean running = false;
    private static String currentVersion = "";
    private static long currentDone = 0L;
    private static long currentTotal = -1L;
    private static long currentSpeedBps = 0L;
    private static String currentRoute = "";

    private volatile AtomicBoolean activeCancel = new AtomicBoolean(false);
    private volatile Thread downloadThread;
    private final java.util.Set<HttpURLConnection> activeConnections =
            Collections.synchronizedSet(new java.util.HashSet<HttpURLConnection>());

    public static void setListener(Listener l) {
        listener = l;
    }

    public static boolean isRunning() {
        synchronized (STATE_LOCK) {
            return running;
        }
    }

    public static String stateJson() {
        try {
            org.json.JSONObject o = new org.json.JSONObject();
            synchronized (STATE_LOCK) {
                o.put("running", running);
                o.put("version", currentVersion == null ? "" : currentVersion);
                o.put("done", currentDone);
                o.put("total", currentTotal);
                o.put("speedBps", currentSpeedBps);
                o.put("route", currentRoute == null ? "" : currentRoute);
            }
            return o.toString();
        } catch (Throwable t) {
            return "{\"running\":false}";
        }
    }

    static String hostOf(String url) {
        try {
            String h = new URL(url).getHost();
            return h == null ? "" : h.toLowerCase(Locale.ROOT);
        } catch (Throwable t) {
            return "";
        }
    }

    static String cnbDownloadPrefix() {
        if (CNB_REPO == null || CNB_REPO.trim().isEmpty()) return "";
        return "https://cnb.cool/" + CNB_REPO.trim() + "/-/releases/download/";
    }

    static String cnbLatestJsonUrl() {
        String p = cnbDownloadPrefix();
        return p.isEmpty() ? "" : (p + "latest/latest.json");
    }

    static String cnbReleasePageUrl() {
        if (CNB_REPO == null || CNB_REPO.trim().isEmpty()) return "";
        return "https://cnb.cool/" + CNB_REPO.trim() + "/-/releases";
    }

    static String cnbMirrorOfGithubAsset(String githubUrl) {
        String prefix = cnbDownloadPrefix();
        if (prefix.isEmpty() || githubUrl == null) return "";
        String ghPrefix = "https://github.com" + RELEASE_DOWNLOAD_PATH_PREFIX;
        if (!githubUrl.startsWith(ghPrefix)) return "";
        return prefix + githubUrl.substring(ghPrefix.length());
    }

    static boolean isCnbHost(String host) {
        return host.equals("cnb.cool") || host.endsWith(".cnb.cool")
                || host.equals("cnb.build") || host.endsWith(".cnb.build")
                || host.equals("myqcloud.com") || host.endsWith(".myqcloud.com")
                || host.equals("cdn-go.cn") || host.endsWith(".cdn-go.cn");
    }

    static boolean isAllowedUpdateUrl(String url) {
        if (url == null || !url.toLowerCase(Locale.ROOT).startsWith("https://")) return false;
        try {
            URL parsed = new URL(url);
            String host = parsed.getHost() == null ? "" : parsed.getHost().toLowerCase(Locale.ROOT);
            String path = parsed.getPath() == null ? "" : parsed.getPath();
            if ("github.com".equals(host)) {
                return path.startsWith(RELEASE_DOWNLOAD_PATH_PREFIX);
            }
            String cnbPrefix = cnbDownloadPrefix();
            if (!cnbPrefix.isEmpty() && url.startsWith(cnbPrefix)) {
                return true;
            }
            for (String m : UPDATE_MIRRORS) {
                String expectedPrefix = m + "https://github.com" + RELEASE_DOWNLOAD_PATH_PREFIX;
                if (url.startsWith(expectedPrefix)) return true;
            }
            return false;
        } catch (Throwable t) {
            return false;
        }
    }

    static boolean isAllowedRedirectUrl(String url) {
        if (url == null || !url.toLowerCase(Locale.ROOT).startsWith("https://")) return false;
        String host = hostOf(url);
        if (host.isEmpty()) return false;
        if (isCnbHost(host)) {
            return !cnbDownloadPrefix().isEmpty();
        }
        for (String h : UPDATE_HOSTS) {
            if (isCnbHost(h)) continue;
            if (host.equals(h) || host.endsWith("." + h)) return true;
        }
        return false;
    }

    static boolean isGithubOwnedHost(String host) {
        return host.equals("github.com") || host.endsWith(".github.com")
                || host.equals("githubusercontent.com") || host.endsWith(".githubusercontent.com");
    }

    static String routeLabelOf(String url) {
        String h = hostOf(url);
        if (isCnbHost(h)) return "国内高速 (CNB)";
        return isGithubOwnedHost(h) ? "GitHub 直连" : "镜像加速";
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent == null) {
            if (!isRunning()) stopSelf();
            return START_NOT_STICKY;
        }
        String action = intent.getAction();
        if (ACTION_CANCEL.equals(action)) {
            requestCancel();
            return START_NOT_STICKY;
        }
        if (ACTION_START.equals(action)) {
            final String[] urls = intent.getStringArrayExtra(EXTRA_URLS);
            final String name = intent.getStringExtra(EXTRA_NAME);
            final String version = intent.getStringExtra(EXTRA_VERSION);
            final String sha256 = intent.getStringExtra(EXTRA_SHA256);
            startDownloadTask(urls, name, version, sha256);
        }
        return START_NOT_STICKY;
    }

    private void abortActiveConnections() {
        List<HttpURLConnection> snapshot;
        synchronized (activeConnections) {
            snapshot = new ArrayList<HttpURLConnection>(activeConnections);
            activeConnections.clear();
        }
        for (HttpURLConnection conn : snapshot) {
            try { conn.disconnect(); } catch (Throwable ignored) {}
        }
    }

    private void requestCancel() {
        activeCancel.set(true);
        abortActiveConnections();
        Thread t = downloadThread;
        if (t != null) t.interrupt();
        NotificationManager nm = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
        if (nm != null) nm.cancel(NOTIF_PROGRESS_ID);
        stopForegroundCompat(true);
        resetState();
        Listener l = listener;
        if (l != null) l.onCancelled();
        stopSelf();
    }

    private static void resetState() {
        synchronized (STATE_LOCK) {
            running = false;
            currentDone = 0L;
            currentTotal = -1L;
            currentSpeedBps = 0L;
            currentRoute = "";
        }
    }

    private void ensureChannels() {
        if (Build.VERSION.SDK_INT < 26) return;
        NotificationManager nm = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
        if (nm == null) return;
        if (nm.getNotificationChannel(CHANNEL_PROGRESS) == null) {
            NotificationChannel prog = new NotificationChannel(
                    CHANNEL_PROGRESS, "更新下载进度", NotificationManager.IMPORTANCE_LOW);
            prog.setDescription("显示应用版本更新的后台下载进度");
            prog.setShowBadge(false);
            nm.createNotificationChannel(prog);
        }
        if (nm.getNotificationChannel(CHANNEL_DONE) == null) {
            NotificationChannel done = new NotificationChannel(
                    CHANNEL_DONE, "更新完成提醒", NotificationManager.IMPORTANCE_DEFAULT);
            done.setDescription("安装包下载完成或失败时提醒");
            nm.createNotificationChannel(done);
        }
    }

    private int immutableFlag() {
        return PendingIntent.FLAG_UPDATE_CURRENT | (Build.VERSION.SDK_INT >= 23 ? PendingIntent.FLAG_IMMUTABLE : 0);
    }

    private void startForegroundCompat(Notification n) {
        if (Build.VERSION.SDK_INT >= 29) {
            startForeground(NOTIF_PROGRESS_ID, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC);
        } else {
            startForeground(NOTIF_PROGRESS_ID, n);
        }
    }

    private void stopForegroundCompat(boolean remove) {
        if (Build.VERSION.SDK_INT >= 24) {
            stopForeground(remove ? STOP_FOREGROUND_REMOVE : STOP_FOREGROUND_DETACH);
        } else {
            @SuppressWarnings("deprecation")
            boolean r = remove;
            stopForeground(r);
        }
    }

    private static String formatMb(long bytes) {
        return String.format(Locale.US, "%.1f MB", bytes / 1048576.0);
    }

    private static String formatSpeed(long bps) {
        if (bps >= 1048576L) return String.format(Locale.US, "%.1f MB/s", bps / 1048576.0);
        if (bps >= 1024L) return (bps / 1024L) + " KB/s";
        return "";
    }

    private Notification buildProgressNotification(
            String version, long done, long total, long speedBps, String route) {
        ensureChannels();
        Notification.Builder b = Build.VERSION.SDK_INT >= 26
                ? new Notification.Builder(this, CHANNEL_PROGRESS)
                : new Notification.Builder(this);

        Intent openApp = new Intent(this, MainActivity.class);
        openApp.addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP | Intent.FLAG_ACTIVITY_CLEAR_TOP);
        PendingIntent contentPi = PendingIntent.getActivity(this, 10, openApp, immutableFlag());

        Intent cancelIntent = new Intent(this, UpdateDownloadService.class);
        cancelIntent.setAction(ACTION_CANCEL);
        PendingIntent cancelPi = PendingIntent.getService(this, 11, cancelIntent, immutableFlag());
        Notification.Action cancelAction = new Notification.Action.Builder(
                android.R.drawable.ic_menu_close_clear_cancel, "取消", cancelPi).build();

        String verLabel = (version == null || version.isEmpty()) ? "点墨更新" : ("点墨 " + version);
        String prefix = (route == null || route.isEmpty()) ? "" : (route + " · ");
        String speed = formatSpeed(speedBps);
        String speedPart = speed.isEmpty() ? "" : (" · " + speed);

        String body;
        boolean indeterminate = total <= 0;
        int pct = 0;
        if (indeterminate) {
            body = prefix + (done > 0 ? ("已下载 " + formatMb(done) + speedPart) : "正在测速选择最快线路…");
        } else {
            pct = (int) Math.max(0L, Math.min(100L, done * 100L / total));
            body = prefix + pct + "% · " + formatMb(done) + " / " + formatMb(total) + speedPart;
        }

        b.setSmallIcon(android.R.drawable.stat_sys_download)
                .setContentTitle("正在下载 " + verLabel)
                .setContentText(body)
                .setProgress(100, pct, indeterminate)
                .setOngoing(true)
                .setOnlyAlertOnce(true)
                .setContentIntent(contentPi)
                .addAction(cancelAction);
        return b.build();
    }

    private void updateProgressNotification(String version, long done, long total, long speedBps, String route) {
        NotificationManager nm = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
        if (nm != null) {
            nm.notify(NOTIF_PROGRESS_ID, buildProgressNotification(version, done, total, speedBps, route));
        }
    }

    private void showCompleteNotification(File apk, String version) {
        ensureChannels();
        Notification.Builder b = Build.VERSION.SDK_INT >= 26
                ? new Notification.Builder(this, CHANNEL_DONE)
                : new Notification.Builder(this);

        Intent installIntent = new Intent(this, MainActivity.class);
        installIntent.setAction(MainActivity.ACTION_INSTALL_UPDATE);
        installIntent.putExtra(MainActivity.EXTRA_APK_NAME, apk.getName());
        installIntent.addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP | Intent.FLAG_ACTIVITY_CLEAR_TOP);
        PendingIntent pi = PendingIntent.getActivity(this, 12, installIntent, immutableFlag());

        String verLabel = (version == null || version.isEmpty()) ? "新版本" : version;
        b.setSmallIcon(android.R.drawable.stat_sys_download_done)
                .setContentTitle("点墨 " + verLabel + " 下载完成")
                .setContentText("点击立即安装更新")
                .setAutoCancel(true)
                .setContentIntent(pi);

        NotificationManager nm = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
        if (nm != null) nm.notify(NOTIF_DONE_ID, b.build());
    }

    private void showErrorNotification(String msg) {
        ensureChannels();
        Notification.Builder b = Build.VERSION.SDK_INT >= 26
                ? new Notification.Builder(this, CHANNEL_DONE)
                : new Notification.Builder(this);

        Intent openApp = new Intent(this, MainActivity.class);
        openApp.addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP | Intent.FLAG_ACTIVITY_CLEAR_TOP);
        PendingIntent pi = PendingIntent.getActivity(this, 13, openApp, immutableFlag());

        b.setSmallIcon(android.R.drawable.stat_notify_error)
                .setContentTitle("点墨更新下载失败")
                .setContentText(msg == null || msg.isEmpty() ? "请检查网络后重试" : msg)
                .setAutoCancel(true)
                .setContentIntent(pi);

        NotificationManager nm = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
        if (nm != null) nm.notify(NOTIF_DONE_ID, b.build());
    }

    private void notifyProgress(long done, long total, long speedBps, String route) {
        String ver;
        synchronized (STATE_LOCK) {
            currentDone = done;
            currentTotal = total;
            currentSpeedBps = speedBps;
            currentRoute = route;
            ver = currentVersion;
        }
        updateProgressNotification(ver, done, total, speedBps, route);
        Listener l = listener;
        if (l != null) l.onProgress(done, total, speedBps, route);
    }

    private void startDownloadTask(final String[] urls, final String name, final String version, final String sha256) {
        final AtomicBoolean taskCancelled = new AtomicBoolean(false);
        String verInit;
        synchronized (STATE_LOCK) {
            if (running) return;
            running = true;
            activeCancel = taskCancelled;
            currentVersion = version == null ? "" : version;
            currentDone = 0L;
            currentTotal = -1L;
            currentSpeedBps = 0L;
            currentRoute = "测速选路中";
            verInit = currentVersion;
        }

        NotificationManager nm = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
        if (nm != null) nm.cancel(NOTIF_DONE_ID);
        try {
            startForegroundCompat(buildProgressNotification(verInit, 0L, -1L, 0L, "测速选路中"));
        } catch (Throwable t) {
            android.util.Log.w("dianmo", "startForeground failed: " + t);
            finishWithError("无法启动前台下载服务", taskCancelled);
            return;
        }

        Thread worker = new Thread(new Runnable() {
            @Override public void run() {
                runDownload(urls, name, verInit, sha256, taskCancelled);
            }
        }, "mdrs-update-dl");
        downloadThread = worker;
        worker.start();
    }

    private static final class Candidate {
        final String originalUrl;
        final String finalUrl;
        final String route;
        final long total;
        final boolean supportsRange;
        final long latencyMs;
        final long probeBps;

        Candidate(String originalUrl, String finalUrl, String route, long total, boolean supportsRange, long latencyMs, long probeBps) {
            this.originalUrl = originalUrl;
            this.finalUrl = finalUrl;
            this.route = route;
            this.total = total;
            this.supportsRange = supportsRange;
            this.latencyMs = latencyMs;
            this.probeBps = probeBps;
        }
    }

    private static long parseTotalFromContentRange(String cr) {
        if (cr == null) return -1L;
        int slash = cr.lastIndexOf('/');
        if (slash < 0 || slash + 1 >= cr.length()) return -1L;
        String tail = cr.substring(slash + 1).trim();
        if ("*".equals(tail)) return -1L;
        try {
            return Long.parseLong(tail);
        } catch (Throwable ignored) {
            return -1L;
        }
    }

    private static final int PROBE_BYTES = 64 * 1024;

    private static Candidate probeOne(String rawUrl) {
        HttpURLConnection conn = null;
        InputStream in = null;
        long t0 = System.currentTimeMillis();
        try {
            conn = (HttpURLConnection) new URL(rawUrl).openConnection();
            conn.setInstanceFollowRedirects(true);
            conn.setConnectTimeout(4500);
            conn.setReadTimeout(4500);
            conn.setRequestProperty("User-Agent", "dianmo-updater");
            conn.setRequestProperty("Accept-Encoding", "identity");
            conn.setRequestProperty("Range", "bytes=0-" + (PROBE_BYTES - 1));
            int code = conn.getResponseCode();
            long tHeaders = System.currentTimeMillis();
            String finalUrl = conn.getURL() != null ? conn.getURL().toString() : rawUrl;
            if (!isAllowedRedirectUrl(finalUrl)) return null;
            if (code != 206 && code != 200) return null;

            long total = (code == 206)
                    ? parseTotalFromContentRange(conn.getHeaderField("Content-Range"))
                    : conn.getContentLengthLong();
            boolean supportsRange = (code == 206) && total > 0L;

            // Read up to 64 KB to measure real throughput rather than 1-byte TTFB.
            // Public proxies often reply quickly to 1 byte then throttle the stream to ~20 KB/s.
            in = conn.getInputStream();
            byte[] buf = new byte[16 * 1024];
            long read = 0L;
            long deadline = tHeaders + 2500L;
            while (read < PROBE_BYTES && System.currentTimeMillis() < deadline) {
                int want = (int) Math.min(buf.length, PROBE_BYTES - read);
                int n = in.read(buf, 0, want);
                if (n <= 0) break;
                read += n;
            }
            long totalMs = Math.max(1L, System.currentTimeMillis() - t0);
            long latencyMs = Math.max(1L, tHeaders - t0);
            long bps = (read > 0L) ? (read * 1000L / totalMs) : 0L;
            return new Candidate(rawUrl, finalUrl, routeLabelOf(rawUrl), total, supportsRange, latencyMs, bps);
        } catch (Throwable ignored) {
            return null;
        } finally {
            if (in != null) try { in.close(); } catch (Throwable ignored) {}
            if (conn != null) {
                try { conn.disconnect(); } catch (Throwable ignored) {}
            }
        }
    }

    private List<Candidate> probeCandidates(List<String> validUrls) {
        final List<Candidate> fast = Collections.synchronizedList(new ArrayList<Candidate>());
        final CountDownLatch firstHit = new CountDownLatch(1);
        final CountDownLatch allDone = new CountDownLatch(validUrls.size());
        final List<Thread> threads = new ArrayList<Thread>(validUrls.size());

        for (final String u : validUrls) {
            Thread t = new Thread(new Runnable() {
                @Override public void run() {
                    try {
                        Candidate c = probeOne(u);
                        if (c != null) {
                            fast.add(c);
                            firstHit.countDown();
                        }
                    } finally {
                        allDone.countDown();
                    }
                }
            }, "mdrs-probe");
            threads.add(t);
            t.start();
        }

        try {
            if (firstHit.await(4500L, TimeUnit.MILLISECONDS)) {
                allDone.await(2000L, TimeUnit.MILLISECONDS);
            }
        } catch (InterruptedException ignored) {
        }

        List<Candidate> ordered;
        synchronized (fast) {
            ordered = new ArrayList<Candidate>(fast);
        }
        Collections.sort(ordered, new Comparator<Candidate>() {
            @Override public int compare(Candidate a, Candidate b) {
                // Score by real measured throughput (with a modest bonus for Range support).
                long scoreA = a.probeBps + (a.supportsRange ? 64L * 1024L : 0L);
                long scoreB = b.probeBps + (b.supportsRange ? 64L * 1024L : 0L);
                int bySpeed = Long.compare(scoreB, scoreA);
                if (bySpeed != 0) return bySpeed;
                return Long.compare(a.latencyMs, b.latencyMs);
            }
        });

        for (String u : validUrls) {
            boolean seen = false;
            for (Candidate c : ordered) {
                if (u.equals(c.originalUrl)) {
                    seen = true;
                    break;
                }
            }
            if (!seen) {
                ordered.add(new Candidate(u, u, routeLabelOf(u), -1L, false, 99999L, 0L));
            }
        }
        return ordered;
    }

    private void runDownload(String[] urls, String name, String version, String sha256, AtomicBoolean taskCancelled) {
        String hash = sha256 == null ? "" : sha256.trim();
        List<String> validUrls = new ArrayList<String>();
        boolean anyAllowed = false;
        String lastError = "没有可用的下载地址";

        if (urls != null) {
            for (String u : urls) {
                if (u == null || u.isEmpty()) continue;
                if (!isAllowedUpdateUrl(u)) {
                    lastError = "更新地址不在允许范围内";
                    continue;
                }
                anyAllowed = true;
                if (!isGithubOwnedHost(hostOf(u)) && hash.isEmpty()) {
                    lastError = "镜像下载缺少校验值";
                    continue;
                }
                if (!validUrls.contains(u)) validUrls.add(u);
            }
        }

        if (!anyAllowed || validUrls.isEmpty()) {
            finishWithError(lastError, taskCancelled);
            return;
        }

        File dir = new File(getCacheDir(), "updates");
        if (!dir.exists() && !dir.mkdirs()) {
            finishWithError("缓存目录不可用", taskCancelled);
            return;
        }
        String safe = (name == null || name.isEmpty())
                ? "update.apk"
                : name.replaceAll("[^A-Za-z0-9._-]", "_");
        if (!safe.endsWith(".apk")) safe = safe + ".apk";
        File out = new File(dir, safe);
        File part = new File(dir, safe + "." + System.nanoTime() + ".part");

        notifyProgress(0L, -1L, 0L, "测速选路中");
        List<Candidate> candidates = probeCandidates(validUrls);
        if (taskCancelled.get()) {
            part.delete();
            return;
        }

        for (int i = 0; i < candidates.size(); i++) {
            if (taskCancelled.get()) {
                part.delete();
                return;
            }
            Candidate c = candidates.get(i);
            boolean hasMore = i + 1 < candidates.size();
            part.delete();
            try {
                downloadCandidate(c, part, hasMore, taskCancelled);
                if (taskCancelled.get()) {
                    part.delete();
                    return;
                }
                if (!hash.isEmpty() && !verifySha256(part, hash)) {
                    part.delete();
                    lastError = "文件校验失败";
                    continue;
                }
                if (out.exists()) out.delete();
                if (!part.renameTo(out)) {
                    copyFile(part, out);
                    part.delete();
                }
                finishWithSuccess(out, version, taskCancelled);
                return;
            } catch (Throwable t) {
                part.delete();
                if (taskCancelled.get()) return;
                lastError = t.getMessage() == null ? "下载失败" : t.getMessage();
            }
        }

        finishWithError("所有下载地址都失败：" + lastError, taskCancelled);
    }

    private void downloadCandidate(Candidate c, File partFile, boolean hasMoreFallbacks, AtomicBoolean taskCancelled) throws Exception {
        if (c.supportsRange && c.total >= 512L * 1024L) {
            downloadSegmented(c, partFile, hasMoreFallbacks, taskCancelled);
        } else {
            downloadSingle(c, partFile, hasMoreFallbacks, taskCancelled);
        }
    }

    private void downloadSegmented(final Candidate c, final File partFile, boolean hasMoreFallbacks, final AtomicBoolean taskCancelled) throws Exception {
        final int threads = c.total >= 2L * 1024L * 1024L ? 4 : 3;
        try (RandomAccessFile raf = new RandomAccessFile(partFile, "rw")) {
            raf.setLength(c.total);
        }

        final AtomicLong downloaded = new AtomicLong(0L);
        final AtomicBoolean abort = new AtomicBoolean(false);
        final AtomicReference<Throwable> workerError = new AtomicReference<Throwable>();
        final CountDownLatch doneLatch = new CountDownLatch(threads);
        final List<Thread> workers = new ArrayList<Thread>(threads);

        long chunkSize = c.total / threads;
        for (int i = 0; i < threads; i++) {
            final long start = i * chunkSize;
            final long end = (i == threads - 1) ? (c.total - 1L) : ((i + 1) * chunkSize - 1L);
            Thread w = new Thread(new Runnable() {
                @Override public void run() {
                    long cur = start;
                    int retries = 0;
                    byte[] buf = new byte[64 * 1024];
                    try (RandomAccessFile raf = new RandomAccessFile(partFile, "rw")) {
                        while (cur <= end && !taskCancelled.get() && !abort.get()) {
                            HttpURLConnection conn = null;
                            InputStream in = null;
                            try {
                                conn = (HttpURLConnection) new URL(c.finalUrl).openConnection();
                                activeConnections.add(conn);
                                conn.setInstanceFollowRedirects(true);
                                conn.setConnectTimeout(7000);
                                conn.setReadTimeout(15000);
                                conn.setRequestProperty("User-Agent", "dianmo-updater");
                                conn.setRequestProperty("Accept-Encoding", "identity");
                                conn.setRequestProperty("Range", "bytes=" + cur + "-" + end);
                                int code = conn.getResponseCode();
                                String eff = conn.getURL() != null ? conn.getURL().toString() : c.finalUrl;
                                if (!isAllowedRedirectUrl(eff)) {
                                    throw new IOException("重定向目标不受信任");
                                }
                                if (code != 206 && !(code == 200 && cur == 0L)) {
                                    throw new IOException("HTTP " + code);
                                }
                                raf.seek(cur);
                                in = conn.getInputStream();
                                int n;
                                while (cur <= end && (n = in.read(buf)) > 0) {
                                    if (taskCancelled.get() || abort.get()) break;
                                    int toWrite = (int) Math.min(n, end - cur + 1L);
                                    raf.write(buf, 0, toWrite);
                                    cur += toWrite;
                                    downloaded.addAndGet(toWrite);
                                }
                                if (cur <= end && !taskCancelled.get() && !abort.get()) {
                                    throw new IOException("分段提前结束");
                                }
                            } catch (Throwable t) {
                                if (taskCancelled.get() || abort.get()) break;
                                retries++;
                                if (retries > 2) {
                                    workerError.compareAndSet(null, t);
                                    abort.set(true);
                                    break;
                                }
                            } finally {
                                if (in != null) try { in.close(); } catch (Throwable ignored) {}
                                if (conn != null) {
                                    activeConnections.remove(conn);
                                    try { conn.disconnect(); } catch (Throwable ignored) {}
                                }
                            }
                        }
                    } catch (Throwable t) {
                        workerError.compareAndSet(null, t);
                        abort.set(true);
                    } finally {
                        doneLatch.countDown();
                    }
                }
            }, "mdrs-seg-" + i);
            workers.add(w);
            w.start();
        }

        long startMs = System.currentTimeMillis();
        long prevMs = startMs;
        long prevBytes = 0L;
        long smoothedBps = 0L;
        String routeText = c.route + " (" + threads + "线程)";
        notifyProgress(0L, c.total, 0L, routeText);

        while (!doneLatch.await(350L, TimeUnit.MILLISECONDS)) {
            if (taskCancelled.get()) {
                abort.set(true);
                abortActiveConnections();
                for (Thread w : workers) w.interrupt();
                throw new IOException("已取消");
            }
            long now = System.currentTimeMillis();
            long bytesNow = downloaded.get();
            long dt = Math.max(1L, now - prevMs);
            long instBps = (bytesNow - prevBytes) * 1000L / dt;
            smoothedBps = smoothedBps == 0L ? instBps : (smoothedBps * 2L + instBps) / 3L;
            prevMs = now;
            prevBytes = bytesNow;
            notifyProgress(bytesNow, c.total, smoothedBps, routeText);

            long elapsed = now - startMs;
            // Fast failover: if another route exists and avg throughput stays below
            // 100 KB/s after 6s (or recent smoothed speed stalls below 32 KB/s after 4s),
            // switch routes immediately instead of grinding for minutes on a throttled proxy.
            boolean tooSlow = (elapsed >= 6000L && bytesNow < elapsed * 100L)
                    || (elapsed >= 4500L && smoothedBps > 0L && smoothedBps < 32L * 1024L && bytesNow < c.total / 2L);
            if (hasMoreFallbacks && tooSlow) {
                abort.set(true);
                abortActiveConnections();
                for (Thread w : workers) w.interrupt();
                throw new IOException("当前线路速度过慢，正在切换更快线路");
            }
        }

        if (taskCancelled.get()) throw new IOException("已取消");
        Throwable err = workerError.get();
        if (err != null) {
            throw err instanceof Exception ? (Exception) err : new IOException(err.getMessage());
        }
        if (downloaded.get() != c.total) {
            throw new IOException("下载不完整（" + downloaded.get() + "/" + c.total + "）");
        }
        notifyProgress(c.total, c.total, smoothedBps, routeText);
    }

    private void downloadSingle(Candidate c, File partFile, boolean hasMoreFallbacks, AtomicBoolean taskCancelled) throws Exception {
        HttpURLConnection conn = null;
        InputStream in = null;
        FileOutputStream fos = null;
        try {
            conn = (HttpURLConnection) new URL(c.finalUrl).openConnection();
            activeConnections.add(conn);
            conn.setInstanceFollowRedirects(true);
            conn.setConnectTimeout(7000);
            conn.setReadTimeout(15000);
            conn.setRequestProperty("User-Agent", "dianmo-updater");
            conn.setRequestProperty("Accept-Encoding", "identity");
            int code = conn.getResponseCode();
            String eff = conn.getURL() != null ? conn.getURL().toString() : c.finalUrl;
            if (!isAllowedRedirectUrl(eff)) throw new IOException("重定向目标不受信任");
            if (code != 200) throw new IOException("HTTP " + code);
            long total = conn.getContentLengthLong();
            if (total <= 0L && c.total > 0L) total = c.total;

            in = conn.getInputStream();
            fos = new FileOutputStream(partFile);
            byte[] buf = new byte[64 * 1024];
            long startMs = System.currentTimeMillis();
            long prevMs = startMs;
            long prevBytes = 0L;
            long smoothedBps = 0L;
            long done = 0L;
            notifyProgress(0L, total, 0L, c.route);

            int n;
            while ((n = in.read(buf)) > 0) {
                if (taskCancelled.get()) throw new IOException("已取消");
                fos.write(buf, 0, n);
                done += n;
                long now = System.currentTimeMillis();
                if (now - prevMs >= 350L) {
                    long dt = Math.max(1L, now - prevMs);
                    long instBps = (done - prevBytes) * 1000L / dt;
                    smoothedBps = smoothedBps == 0L ? instBps : (smoothedBps * 2L + instBps) / 3L;
                    prevMs = now;
                    prevBytes = done;
                    notifyProgress(done, total, smoothedBps, c.route);

                    long elapsed = now - startMs;
                    boolean tooSlow = (elapsed >= 6000L && done < elapsed * 100L)
                            || (elapsed >= 4500L && smoothedBps > 0L && smoothedBps < 32L * 1024L && (total <= 0L || done < total / 2L));
                    if (hasMoreFallbacks && tooSlow) {
                        throw new IOException("当前线路速度过慢，正在切换更快线路");
                    }
                }
            }
            if (total > 0L && done != total) {
                throw new IOException("下载不完整（" + done + "/" + total + "）");
            }
            notifyProgress(done, total > 0L ? total : done, smoothedBps, c.route);
        } finally {
            if (fos != null) try { fos.close(); } catch (Throwable ignored) {}
            if (in != null) try { in.close(); } catch (Throwable ignored) {}
            if (conn != null) {
                activeConnections.remove(conn);
                try { conn.disconnect(); } catch (Throwable ignored) {}
            }
        }
    }

    private static boolean verifySha256(File file, String expectedHex) throws Exception {
        MessageDigest md = MessageDigest.getInstance("SHA-256");
        byte[] buf = new byte[64 * 1024];
        try (InputStream in = new FileInputStream(file)) {
            int n;
            while ((n = in.read(buf)) > 0) {
                md.update(buf, 0, n);
            }
        }
        StringBuilder sb = new StringBuilder(64);
        for (byte b : md.digest()) {
            sb.append(String.format(Locale.US, "%02x", b));
        }
        return sb.toString().equalsIgnoreCase(expectedHex);
    }

    private static void copyFile(File src, File dst) throws IOException {
        byte[] buf = new byte[64 * 1024];
        try (InputStream in = new FileInputStream(src); FileOutputStream out = new FileOutputStream(dst)) {
            int n;
            while ((n = in.read(buf)) > 0) out.write(buf, 0, n);
        }
    }

    private void finishWithSuccess(File apk, String version, AtomicBoolean taskCancelled) {
        if (taskCancelled != activeCancel) return;
        stopForegroundCompat(true);
        NotificationManager nm = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
        if (nm != null) nm.cancel(NOTIF_PROGRESS_ID);
        resetState();
        showCompleteNotification(apk, version);
        Listener l = listener;
        if (l != null) l.onComplete(apk, version);
        stopSelf();
    }

    private void finishWithError(String msg, AtomicBoolean taskCancelled) {
        if (taskCancelled != activeCancel) return;
        stopForegroundCompat(true);
        NotificationManager nm = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
        if (nm != null) nm.cancel(NOTIF_PROGRESS_ID);
        resetState();
        showErrorNotification(msg);
        Listener l = listener;
        if (l != null) l.onError(msg);
        stopSelf();
    }
}
