package ar.tapwing;

import android.app.Activity;
import android.content.Intent;
import android.content.IntentFilter;
import android.os.BatteryManager;
import android.provider.Settings;
import android.view.Display;
import android.view.WindowManager;
import android.webkit.JavascriptInterface;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * The only parts of the tablet the page can use: battery data, this window's brightness and
 * updating the app with the APK from the PC.
 * The maths and timing live in the page, so they can change without reinstalling the app.
 */
final class Tablet {
    private final MainActivity app;

    Tablet(MainActivity app) {
        this.app = app;
    }

    @JavascriptInterface
    public String state() {
        JSONObject r = new JSONObject();
        try {
            Intent b = app.registerReceiver(null, new IntentFilter(Intent.ACTION_BATTERY_CHANGED));
            if (b != null) {
                r.put("level", 100.0 * b.getIntExtra(BatteryManager.EXTRA_LEVEL, 0) / Math.max(1, b.getIntExtra(BatteryManager.EXTRA_SCALE, 100)));
                r.put("plugged", b.getIntExtra(BatteryManager.EXTRA_PLUGGED, 0) != 0);
                r.put("mV", b.getIntExtra(BatteryManager.EXTRA_VOLTAGE, 0));
                r.put("degrees", b.getIntExtra(BatteryManager.EXTRA_TEMPERATURE, 0) / 10.0);
            }
            BatteryManager m = app.getSystemService(BatteryManager.class);
            r.put("uAh", m.getIntProperty(BatteryManager.BATTERY_PROPERTY_CHARGE_COUNTER));
            r.put("brightness", Settings.System.getInt(app.getContentResolver(), Settings.System.SCREEN_BRIGHTNESS, 128) / 255.0);
            Display d = app.getDisplay();
            if (d != null) {
                r.put("hz", d.getRefreshRate());
                JSONArray hz = new JSONArray();
                for (Display.Mode x : d.getSupportedModes()) hz.put(x.getRefreshRate());
                r.put("rates", hz);
            }
        } catch (Exception partial) {
            // Return whatever could be read.
        }
        return r.toString();
    }

    /** From 0.01 to 1. A negative value goes back to the tablet's brightness. */
    @JavascriptInterface
    public void brightness(double v) {
        float b = Double.isNaN(v) || v < 0 ? WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_NONE : (float) Math.max(0.01, Math.min(1, v));
        app.runOnUiThread(() -> {
            WindowManager.LayoutParams p = app.getWindow().getAttributes();
            p.screenBrightness = b;
            app.getWindow().setAttributes(p);
        });
    }

    /** At rest, asks for the lowest refresh rate the screen offers. */
    @JavascriptInterface
    public void rest(boolean on) {
        app.runOnUiThread(() -> refreshRate(app, on));
    }

    @JavascriptInterface
    public String version() {
        return Updater.state(app);
    }

    @JavascriptInterface
    public void checkForUpdate() {
        Updater.search(app.getApplicationContext(), app.address());
    }

    /** Opens Android's permission if missing; installs if granted. */
    @JavascriptInterface
    public void update() {
        if (app.getPackageManager().canRequestPackageInstalls()) Updater.install(app.getApplicationContext(), app.address());
        else app.runOnUiThread(() -> Updater.permission(app));
    }

    static void normal(Activity app) {
        WindowManager.LayoutParams p = app.getWindow().getAttributes();
        p.screenBrightness = WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_NONE;
        app.getWindow().setAttributes(p);
        refreshRate(app, false);
    }

    private static void refreshRate(Activity app, boolean low) {
        Display d = app.getDisplay();
        if (d == null) return;
        int mode = 0;
        if (low) {
            Display.Mode m = d.getMode();
            for (Display.Mode x : d.getSupportedModes()) {
                boolean same = x.getPhysicalWidth() == m.getPhysicalWidth() && x.getPhysicalHeight() == m.getPhysicalHeight();
                if (same && x.getRefreshRate() < m.getRefreshRate()) m = x;
            }
            mode = m.getModeId();
        }
        WindowManager.LayoutParams p = app.getWindow().getAttributes();
        p.preferredDisplayModeId = mode;
        app.getWindow().setAttributes(p);
    }
}
