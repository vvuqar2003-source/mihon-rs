package eu.kanade.tachiyomi.source.model;

import java.util.List;
import java.util.Objects;
import kotlin.jvm.internal.DefaultConstructorMarker;

/** Java port of Mikeyomi's source-api `Filter` hierarchy (Kotlin binary compatible). */
public abstract class Filter {
    private final String name;
    private Object state;

    protected Filter(String name, Object state) {
        this.name = name;
        this.state = state;
    }

    public String getName() {
        return name;
    }

    public Object getState() {
        return state;
    }

    public void setState(Object state) {
        this.state = state;
    }

    @Override
    public boolean equals(Object other) {
        if (this == other) {
            return true;
        }
        if (!(other instanceof Filter)) {
            return false;
        }
        Filter that = (Filter) other;
        return Objects.equals(name, that.name) && Objects.equals(state, that.state);
    }

    @Override
    public int hashCode() {
        int result = name == null ? 0 : name.hashCode();
        return 31 * result + (state == null ? 0 : state.hashCode());
    }

    @Override
    public String toString() {
        return getClass().getSimpleName() + "(name=" + name + ", state=" + state + ")";
    }

    public static class Header extends Filter {
        public Header(String name) {
            super(name, Integer.valueOf(0));
        }
    }

    public static class Separator extends Filter {
        public Separator() {
            this("");
        }

        public Separator(String name) {
            super(name, Integer.valueOf(0));
        }

        public Separator(String name, int mask, DefaultConstructorMarker marker) {
            this((mask & 1) != 0 ? "" : name);
        }
    }

    public static abstract class Select extends Filter {
        private final Object[] values;

        protected Select(String name, Object[] values, int state) {
            super(name, Integer.valueOf(state));
            this.values = values;
        }

        protected Select(String name, Object[] values, int state, int mask, DefaultConstructorMarker marker) {
            this(name, values, (mask & 4) != 0 ? 0 : state);
        }

        public Object[] getValues() {
            return values;
        }
    }

    public static abstract class Text extends Filter {
        protected Text(String name, String state) {
            super(name, state);
        }

        protected Text(String name, String state, int mask, DefaultConstructorMarker marker) {
            this(name, (mask & 2) != 0 ? "" : state);
        }
    }

    public static abstract class CheckBox extends Filter {
        protected CheckBox(String name, boolean state) {
            super(name, Boolean.valueOf(state));
        }

        protected CheckBox(String name, boolean state, int mask, DefaultConstructorMarker marker) {
            this(name, (mask & 2) != 0 ? false : state);
        }
    }

    public static abstract class TriState extends Filter {
        public static final int STATE_IGNORE = 0;
        public static final int STATE_INCLUDE = 1;
        public static final int STATE_EXCLUDE = 2;

        protected TriState(String name, int state) {
            super(name, Integer.valueOf(state));
        }

        protected TriState(String name, int state, int mask, DefaultConstructorMarker marker) {
            this(name, (mask & 2) != 0 ? STATE_IGNORE : state);
        }

        public boolean isIgnored() {
            return ((Integer) getState()).intValue() == STATE_IGNORE;
        }

        public boolean isIncluded() {
            return ((Integer) getState()).intValue() == STATE_INCLUDE;
        }

        public boolean isExcluded() {
            return ((Integer) getState()).intValue() == STATE_EXCLUDE;
        }
    }

    public static abstract class Group extends Filter {
        protected Group(String name, List state) {
            super(name, state);
        }
    }

    public static abstract class Sort extends Filter {
        private final String[] values;

        protected Sort(String name, String[] values, Selection state) {
            super(name, state);
            this.values = values;
        }

        protected Sort(String name, String[] values, Selection state, int mask, DefaultConstructorMarker marker) {
            this(name, values, (mask & 4) != 0 ? null : state);
        }

        public String[] getValues() {
            return values;
        }

        public static final class Selection {
            private final int index;
            private final boolean ascending;

            public Selection(int index, boolean ascending) {
                this.index = index;
                this.ascending = ascending;
            }

            public int getIndex() {
                return index;
            }

            public boolean getAscending() {
                return ascending;
            }

            public int component1() {
                return index;
            }

            public boolean component2() {
                return ascending;
            }

            public Selection copy(int index, boolean ascending) {
                return new Selection(index, ascending);
            }

            @Override
            public boolean equals(Object other) {
                if (this == other) {
                    return true;
                }
                if (!(other instanceof Selection)) {
                    return false;
                }
                Selection that = (Selection) other;
                return index == that.index && ascending == that.ascending;
            }

            @Override
            public int hashCode() {
                return 31 * index + (ascending ? 1231 : 1237);
            }

            @Override
            public String toString() {
                return "Selection(index=" + index + ", ascending=" + ascending + ")";
            }
        }
    }
}
