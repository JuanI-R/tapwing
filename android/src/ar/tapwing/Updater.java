package ar.tapwing;

import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageInfo;
import android.content.pm.PackageInstaller;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.Build;
import android.provider.Settings;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import org.json.JSONException;
import org.json.JSONObject;

/**
 * Fetches the APK from the PC and installs it on top. Android rejects any that lacks
 * this app's signature, so another PC on the network cannot sneak one in.
 * The page decides when to check and when to install.
 */
public final class Updater extends BroadcastReceiver {
    private static final String RESULT = "ar.tapwing.INSTALL_RESULT";
    private static final int MAX_SIZE = 30 << 20;

    private static volatile String available, error;
    private static volatile boolean busy;

    /** Called by Android: install result and app just updated. */
    @Override
    @SuppressWarnings("deprecation")
    public void onReceive(Context c, Intent i) {
        if (Intent.ACTION_MY_PACKAGE_REPLACED.equals(i.getAction())) {
            open(c, new Intent(c, MainActivity.class));
            return;
        }
        if (!RESULT.equals(i.getAction())) return;
        int s = i.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE);
        if (s == PackageInstaller.STATUS_PENDING_USER_ACTION) {
            // Android asks for confirmation the first time.
            Intent question = i.getParcelableExtra(Intent.EXTRA_INTENT);
            if (question != null) open(c, question);
            busy = false;
        } else if (s != PackageInstaller.STATUS_SUCCESS) {
            busy = false;
            error = s == PackageInstaller.STATUS_FAILURE_ABORTED ? "You cancelled the update"
                    : s == PackageInstaller.STATUS_FAILURE_BLOCKED ? "The tablet blocked the installation. Check Auto Blocker in Settings"
                    : "Could not install: " + i.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE);
        }
    }

    private static void open(Context c, Intent i) {
        try {
            c.startActivity(i.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
        } catch (RuntimeException denied) {
            // Android may prevent it from opening by itself: the icon is still there.
        }
    }

    static String state(Context c) {
        JSONObject r = new JSONObject();
        try {
            r.put("version", current(c).versionName);
            r.put("available", available);
            r.put("busy", busy);
            r.put("error", error);
            r.put("permission", c.getPackageManager().canRequestPackageInstalls());
        } catch (JSONException | PackageManager.NameNotFoundException partial) {
            // Return whatever could be read.
        }
        return r.toString();
    }

    /** Downloads the APK from the PC (about 30 KB) and checks whether it is newer. */
    static void search(Context c, String base) {
        perform(() -> available = download(c, base) ? read(c).versionName : null, null);
    }

    /** Opens Android's permission for this app to install. Granted only once. */
    static void permission(Context c) {
        open(c, new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:" + c.getPackageName())));
    }

    static void install(Context c, String base) {
        perform(() -> {
            if (!download(c, base)) {
                available = null;
                busy = false;
                return;
            }
            PackageInstaller pi = c.getPackageManager().getPackageInstaller();
            PackageInstaller.SessionParams p = new PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL);
            p.setAppPackageName(c.getPackageName());
            if (Build.VERSION.SDK_INT >= 31) p.setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED);
            int id = pi.createSession(p);
            try (PackageInstaller.Session s = pi.openSession(id)) {
                File f = file(c);
                try (InputStream from = new FileInputStream(f); OutputStream a = s.openWrite("tapwing", 0, f.length())) {
                    copy(from, a);
                    s.fsync(a);
                }
                Intent notice = new Intent(RESULT).setClass(c, Updater.class);
                // Mutable because Android adds the result; it targets this class only.
                int mode = PendingIntent.FLAG_UPDATE_CURRENT | (Build.VERSION.SDK_INT >= 31 ? PendingIntent.FLAG_MUTABLE : 0);
                s.commit(PendingIntent.getBroadcast(c, 1, notice, mode).getIntentSender());
            }
        }, "Could not update");
    }

    private interface Task {
        void run() throws Exception;
    }

    /** With `notice` it is an installation: stays busy until Android answers. */
    private static void perform(Task t, String notice) {
        synchronized (Updater.class) {
            if (busy) return;
            busy = true;
        }
        error = null;
        new Thread(() -> {
            try {
                t.run();
                if (notice == null) busy = false;
            } catch (Exception e) {
                if (notice != null) error = notice + ": " + e.getMessage();
                busy = false;
            }
        }).start();
    }

    private static File file(Context c) {
        return new File(c.getCacheDir(), "update.apk");
    }

    private static PackageInfo current(Context c) throws PackageManager.NameNotFoundException {
        return c.getPackageManager().getPackageInfo(c.getPackageName(), 0);
    }

    private static PackageInfo read(Context c) {
        return c.getPackageManager().getPackageArchiveInfo(file(c).getPath(), 0);
    }

    private static boolean download(Context c, String base) throws Exception {
        HttpURLConnection h = (HttpURLConnection) new URL(base + "/app").openConnection();
        h.setConnectTimeout(4000);
        h.setReadTimeout(8000);
        h.setInstanceFollowRedirects(false);
        try {
            if (h.getResponseCode() != 200) return false;
            try (InputStream from = h.getInputStream(); OutputStream a = new FileOutputStream(file(c))) {
                copy(from, a);
            }
        } finally {
            h.disconnect();
        }
        PackageInfo n = read(c);
        return n != null && c.getPackageName().equals(n.packageName) && n.getLongVersionCode() > current(c).getLongVersionCode();
    }

    private static void copy(InputStream from, OutputStream a) throws java.io.IOException {
        byte[] b = new byte[16384];
        int total = 0;
        for (int n; (n = from.read(b)) > 0; ) {
            if ((total += n) > MAX_SIZE) throw new java.io.IOException("the file is too large");
            a.write(b, 0, n);
        }
    }
}
