package demo;

/**
 * P29: the non-foldable statement in {@link Constants}' `<clinit>` stores here.
 * Nothing reads {@link #value}, so dropping the store is not observable.
 */
final class Sink {
    static int value;
}
