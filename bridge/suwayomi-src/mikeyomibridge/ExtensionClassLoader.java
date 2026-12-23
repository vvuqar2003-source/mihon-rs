package mikeyomibridge;

import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.net.URL;
import java.net.URLClassLoader;
import java.util.ArrayList;
import java.util.Collections;
import java.util.Enumeration;
import java.util.List;
import org.objectweb.asm.ClassReader;
import org.objectweb.asm.ClassVisitor;
import org.objectweb.asm.MethodVisitor;
import org.objectweb.asm.Opcodes;

/**
 * Child-first extension class loader (same lookup order as Suwayomi's ChildFirstURLClassLoader:
 * system loader, then the extension jar, then the parent) with one deliberate substitution:
 * TachiyomiX's captcha overlay controller {@code keiyoushi.c.a} is replaced by the bridge's
 * dialog-free implementation when the jar's version exposes the expected constructor signature.
 *
 * <p>The replacement lives in its own sibling directory (bridge/suwayomi-overlay-classes) and is
 * loaded by a separate URLClassLoader. It must not sit on the system classpath directory: Windows
 * file names are case-insensitive, so a system-classpath entry keiyoushi/c/a.class would shadow the
 * extension's unrelated class keiyoushi/c/A.class and fail with "wrong name".
 */
public final class ExtensionClassLoader extends URLClassLoader {
    private static final String OVERLAY_CONTROLLER = "keiyoushi.c.a";
    private static final String OVERLAY_CONSTRUCTOR =
            "(Landroid/webkit/WebView;ZLkotlin/jvm/functions/Function0;Lkotlin/jvm/functions/Function0;"
                    + "Lkotlin/jvm/functions/Function0;Lkotlin/jvm/functions/Function1;I)V";
    private final ClassLoader systemLoader = getSystemClassLoader();

    private static final Object OVERLAY_LOCK = new Object();
    private static URLClassLoader overlayLoader;
    private static Class<?> overlayClass;

    public ExtensionClassLoader(URL[] urls, ClassLoader parent) {
        super(urls, parent);
    }

    @Override
    protected Class<?> loadClass(String name, boolean resolve) throws ClassNotFoundException {
        Class<?> loaded = findLoadedClass(name);
        if (loaded == null && OVERLAY_CONTROLLER.equals(name) && jarHasExpectedOverlayApi()) {
            loaded = overlayController();
            if (resolve) {
                resolveClass(loaded);
            }
            return loaded;
        }
        if (loaded == null && systemLoader != null) {
            try {
                loaded = systemLoader.loadClass(name);
            } catch (ClassNotFoundException ignored) {
                // fall through to jar / parent
            }
        }
        if (loaded == null) {
            try {
                loaded = findClass(name);
            } catch (ClassNotFoundException missing) {
                loaded = super.loadClass(name, resolve);
            }
        }
        if (resolve) {
            resolveClass(loaded);
        }
        return loaded;
    }

    private static Class<?> overlayController() throws ClassNotFoundException {
        synchronized (OVERLAY_LOCK) {
            if (overlayClass != null) {
                return overlayClass;
            }
            if (overlayLoader == null) {
                overlayLoader = createOverlayLoader();
            }
            overlayClass = overlayLoader.loadClass(OVERLAY_CONTROLLER);
            return overlayClass;
        }
    }

    private static URLClassLoader createOverlayLoader() throws ClassNotFoundException {
        try {
            File overlayDir = null;
            String configured = System.getProperty("mikeyomi.overlay.classes");
            if (configured != null && !configured.isEmpty()) {
                overlayDir = new File(configured);
            }
            if (overlayDir == null || !overlayDir.isDirectory()) {
                // bridge/suwayomi-classes/ -> bridge/suwayomi-overlay-classes/
                URL classesUrl = SuwayomiMain.class.getProtectionDomain().getCodeSource().getLocation();
                File classesDir = new File(classesUrl.toURI());
                overlayDir = new File(classesDir.getParentFile(), "suwayomi-overlay-classes");
            }
            if (!overlayDir.isDirectory()) {
                throw new ClassNotFoundException(
                        "captcha overlay classes directory not found: " + overlayDir);
            }
            return new URLClassLoader(new URL[] {overlayDir.toURI().toURL()},
                    ExtensionClassLoader.class.getClassLoader());
        } catch (ClassNotFoundException error) {
            throw error;
        } catch (Exception error) {
            ClassNotFoundException wrapped = new ClassNotFoundException(
                    "captcha overlay loader unavailable: " + error);
            wrapped.initCause(error);
            throw wrapped;
        }
    }

    /** Reads the extension jar's own keiyoushi/c/a.class bytes (without defining it) and checks its API. */
    private boolean jarHasExpectedOverlayApi() {
        URL url = findResource(OVERLAY_CONTROLLER.replace('.', '/') + ".class");
        if (url == null) {
            return false;
        }
        try (InputStream in = url.openStream()) {
            ClassReader reader = new ClassReader(in);
            final boolean[] found = {false};
            reader.accept(new ClassVisitor(Opcodes.ASM9) {
                @Override
                public MethodVisitor visitMethod(int access, String name, String descriptor,
                        String signature, String[] exceptions) {
                    if ("<init>".equals(name) && OVERLAY_CONSTRUCTOR.equals(descriptor)) {
                        found[0] = true;
                    }
                    return null;
                }
            }, ClassReader.SKIP_CODE | ClassReader.SKIP_DEBUG | ClassReader.SKIP_FRAMES);
            return found[0];
        } catch (IOException | RuntimeException error) {
            System.err.println("[captcha] could not inspect extension overlay controller: " + error);
            return false;
        }
    }

    @Override
    public URL getResource(String name) {
        URL url = systemLoader == null ? null : systemLoader.getResource(name);
        if (url != null) {
            return url;
        }
        url = findResource(name);
        return url != null ? url : super.getResource(name);
    }

    @Override
    public Enumeration<URL> getResources(String name) throws IOException {
        List<URL> urls = new ArrayList<>();
        if (systemLoader != null) {
            Enumeration<URL> system = systemLoader.getResources(name);
            while (system.hasMoreElements()) {
                urls.add(system.nextElement());
            }
        }
        Enumeration<URL> local = findResources(name);
        while (local.hasMoreElements()) {
            urls.add(local.nextElement());
        }
        ClassLoader parent = getParent();
        if (parent != null) {
            Enumeration<URL> inherited = parent.getResources(name);
            while (inherited.hasMoreElements()) {
                urls.add(inherited.nextElement());
            }
        }
        return Collections.enumeration(urls);
    }
}
