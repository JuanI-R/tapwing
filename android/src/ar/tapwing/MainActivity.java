package ar.tapwing;

import android.app.Activity;
import android.content.SharedPreferences;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.text.InputType;
import android.view.Gravity;
import android.view.View;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;
import android.webkit.CookieManager;
import android.webkit.RenderProcessGoneDetail;
import android.webkit.WebResourceError;
import android.webkit.WebResourceRequest;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.Button;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;

/** Shows the screen served by the PC. All the logic lives on the other side. */
public class MainActivity extends Activity {
    private static final long CHECK_EVERY = 5000;
    /** After 5 minutes without the PC, the tablet is allowed to sleep. */
    private static final int SLEEP_AFTER = 60;

    private final Handler handler = new Handler(Looper.getMainLooper());
    private SharedPreferences prefs;
    private FrameLayout root;
    private WebView web;
    private View waiting;
    private TextView detail;
    /** Also read by the updater, from another thread. */
    private volatile String pc;
    private boolean failed, searching, visible;
    private int misses;

    @Override
    protected void onCreate(Bundle b) {
        super.onCreate(b);
        prefs = getPreferences(MODE_PRIVATE);
        root = new FrameLayout(this);
        createWeb();
        waiting = createWaiting();
        root.addView(waiting);
        setContentView(root);
        fullScreen();
        pc = prefs.getString("pc", null);
        if (pc != null) load(); else search();
    }

    private void createWeb() {
        web = new WebView(this);
        web.setBackgroundColor(Color.BLACK);
        web.setOverScrollMode(View.OVER_SCROLL_NEVER);
        WebSettings s = web.getSettings();
        s.setJavaScriptEnabled(true);
        s.setDomStorageEnabled(true);
        s.setAllowFileAccess(false);
        s.setAllowContentAccess(false);
        s.setTextZoom(100);
        web.addJavascriptInterface(new Tablet(this), "Tablet");
        web.setWebViewClient(new WebViewClient() {
            @Override
            public boolean shouldOverrideUrlLoading(WebView v, WebResourceRequest r) {
                // Never leaves the deck.
                return !r.getUrl().toString().startsWith(base(pc) + "/");
            }

            @Override
            public void onReceivedError(WebView v, WebResourceRequest r, WebResourceError e) {
                if (r.isForMainFrame()) {
                    failed = true;
                    Tablet.normal(MainActivity.this);
                    waiting.setVisibility(View.VISIBLE);
                    search();
                }
            }

            @Override
            public void onPageFinished(WebView v, String url) {
                if (!failed && url.startsWith("http")) waiting.setVisibility(View.GONE);
            }

            @Override
            public boolean onRenderProcessGone(WebView v, RenderProcessGoneDetail d) {
                // Android closed the embedded browser to free memory.
                root.removeView(v);
                v.destroy();
                createWeb();
                if (pc != null) load();
                return true;
            }
        });
        root.addView(web, 0);
    }

    String address() {
        return base(pc);
    }

    private static String base(String pc) {
        return "http://" + pc + ":" + Finder.PORT;
    }

    private void load() {
        failed = false;
        web.loadUrl(base(pc) + "/");
    }

    private String token() {
        String c = pc == null ? null : CookieManager.getInstance().getCookie(base(pc));
        if (c != null) {
            for (String x : c.split(";")) {
                if (x.trim().startsWith("tapwing=")) return x.trim().substring("tapwing=".length());
            }
        }
        return null;
    }

    private void search() {
        if (searching) return;
        searching = true;
        detail.setText("Looking for the PC on your network…");
        String token = token();
        new Thread(() -> {
            Finder.Pc r = Finder.search(token);
            handler.post(() -> found(r, token));
        }).start();
    }

    private void found(Finder.Pc r, String token) {
        searching = false;
        if (isDestroyed()) return;
        // A paired tablet only switches to the same PC: another one
        // may be an impostor or someone else's.
        if (r == null || (token != null && !r.known)) {
            detail.setText("PC not found. Check that Tapwing is running on the PC and that the tablet is on the same WiFi. Still looking.");
            return;
        }
        boolean changed = !r.address.equals(pc);
        if (changed && token != null) {
            CookieManager.getInstance().setCookie(base(r.address),
                    "tapwing=" + token + "; Path=/; HttpOnly; SameSite=Strict; Max-Age=34560000");
        }
        if (changed || failed) use(r.address);
    }

    private void use(String address) {
        pc = address;
        prefs.edit().putString("pc", pc).apply();
        load();
    }

    /** Every 5 seconds: if the screen lost the PC, look for it in case its address changed. */
    private final Runnable check = new Runnable() {
        @Override
        public void run() {
            if (!visible) return;
            if (pc == null || failed) {
                count(true);
                search();
            } else {
                web.evaluateJavascript("(()=>{const o=document.querySelector('#off');return !!o&&!o.hidden})()", r -> count("true".equals(r)));
            }
            handler.postDelayed(this, CHECK_EVERY);
        }
    };

    private void count(boolean lost) {
        misses = lost ? misses + 1 : 0;
        if (!failed && misses >= 2 && misses % 2 == 0) search();
        if (misses < SLEEP_AFTER) getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        else getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
    }

    @Override
    protected void onStart() {
        super.onStart();
        visible = true;
        misses = 0;
        web.onResume();
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        handler.removeCallbacks(check);
        handler.postDelayed(check, CHECK_EVERY);
    }

    @Override
    protected void onStop() {
        super.onStop();
        visible = false;
        handler.removeCallbacks(check);
        CookieManager.getInstance().flush();
        web.onPause();
    }

    @Override
    protected void onDestroy() {
        super.onDestroy();
        handler.removeCallbacksAndMessages(null);
        web.destroy();
    }

    /** Back does nothing, to avoid leaving by accident. Use the home gesture to leave. */
    @Override
    @SuppressWarnings("deprecation")
    public void onBackPressed() {}

    @Override
    public void onWindowFocusChanged(boolean focus) {
        super.onWindowFocusChanged(focus);
        if (focus) fullScreen();
    }

    private void fullScreen() {
        getWindow().setDecorFitsSystemWindows(false);
        WindowInsetsController c = getWindow().getInsetsController();
        if (c == null) return;
        c.setSystemBarsBehavior(WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
        c.hide(WindowInsets.Type.systemBars());
    }

    // ---- Waiting screen ----

    private int dp(float n) {
        return Math.round(n * getResources().getDisplayMetrics().density);
    }

    private TextView label(String t, int size) {
        TextView v = new TextView(this);
        v.setText(t);
        v.setTextSize(size);
        v.setTextColor(Color.WHITE);
        v.setGravity(Gravity.CENTER);
        return v;
    }

    private GradientDrawable rounded(int color, int radius) {
        GradientDrawable g = new GradientDrawable();
        g.setColor(color);
        g.setCornerRadius(dp(radius));
        return g;
    }

    private View createWaiting() {
        LinearLayout l = new LinearLayout(this);
        l.setOrientation(LinearLayout.VERTICAL);
        l.setGravity(Gravity.CENTER);
        l.setClickable(true);
        l.setBackground(new GradientDrawable(GradientDrawable.Orientation.TL_BR, new int[] {0xFF6D78FF, 0xFF4650D8, 0xFF2F2F9C}));
        TextView t = label("Tapwing", 40);
        t.setTypeface(Typeface.create("sans-serif-black", Typeface.NORMAL));
        l.addView(t);
        detail = label("Connecting to the PC…", 18);
        LinearLayout.LayoutParams p = new LinearLayout.LayoutParams(dp(560), LinearLayout.LayoutParams.WRAP_CONTENT);
        p.setMargins(0, dp(10), 0, dp(28));
        l.addView(detail, p);

        LinearLayout row = new LinearLayout(this);
        EditText ip = new EditText(this);
        ip.setHint("Or type the address, e.g. 192.168.0.10");
        ip.setHintTextColor(0xB3FFFFFF);
        ip.setTextColor(Color.WHITE);
        ip.setInputType(InputType.TYPE_CLASS_PHONE);
        ip.setSingleLine(true);
        ip.setBackground(rounded(0x47000000, 26));
        ip.setPadding(dp(22), 0, dp(22), 0);
        row.addView(ip, new LinearLayout.LayoutParams(dp(360), dp(52)));
        Button go = new Button(this);
        go.setText("Connect");
        go.setAllCaps(false);
        go.setTextSize(16);
        go.setTextColor(0xFF3A42BD);
        go.setBackground(rounded(Color.WHITE, 26));
        LinearLayout.LayoutParams q = new LinearLayout.LayoutParams(dp(130), dp(52));
        q.setMarginStart(dp(10));
        row.addView(go, q);
        go.setOnClickListener(v -> {
            String d = ip.getText().toString().trim();
            if (d.matches("(\\d{1,3}\\.){3}\\d{1,3}")) {
                detail.setText("Connecting to " + d + "…");
                use(d);
            } else {
                detail.setText("The address is four numbers separated by dots. You can see it on the PC, at localhost:3301/pc.");
            }
        });
        l.addView(row, new LinearLayout.LayoutParams(LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT));
        return l;
    }
}
