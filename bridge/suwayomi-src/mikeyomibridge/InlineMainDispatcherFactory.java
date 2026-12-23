package mikeyomibridge;

import java.util.List;
import kotlin.coroutines.CoroutineContext;
import kotlinx.coroutines.MainCoroutineDispatcher;
import kotlinx.coroutines.internal.MainDispatcherFactory;

/**
 * ServiceLoader entry (META-INF/services/kotlinx.coroutines.internal.MainDispatcherFactory) that
 * provides Dispatchers.Main for the embedded Suwayomi runtime without kotlinx-coroutines-android.
 * The worker handles one request at a time on a single thread, so "main" work can simply run inline.
 */
public final class InlineMainDispatcherFactory implements MainDispatcherFactory {
    @Override
    public int getLoadPriority() {
        return Integer.MAX_VALUE;
    }

    @Override
    public MainCoroutineDispatcher createDispatcher(List<? extends MainDispatcherFactory> allFactories) {
        return InlineMainDispatcher.INSTANCE;
    }

    @Override
    public String hintOnError() {
        return null;
    }

    public static final class InlineMainDispatcher extends MainCoroutineDispatcher {
        public static final InlineMainDispatcher INSTANCE = new InlineMainDispatcher();

        private InlineMainDispatcher() {
        }

        @Override
        public MainCoroutineDispatcher getImmediate() {
            return this;
        }

        @Override
        public boolean isDispatchNeeded(CoroutineContext context) {
            return false;
        }

        @Override
        public void dispatch(CoroutineContext context, Runnable block) {
            block.run();
        }

        @Override
        public String toString() {
            return "Dispatchers.Main[mikeyomi-inline]";
        }
    }
}
