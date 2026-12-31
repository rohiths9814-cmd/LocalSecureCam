// The app's look: a calm light background, white cards with soft shadows,
// a deep navy "control" card for the most important status, one indigo
// accent, and small moving touches (a pulsing REC dot, cards that fade in,
// buttons that give a little under your thumb).

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

class AppColors {
  static const accent = Color(0xFF4F5BFF);
  static const accentDeep = Color(0xFF3138C9);
  static const violet = Color(0xFF8B5CF6);
  static const background = Color(0xFFF3F5FA);
  static const card = Colors.white;
  static const line = Color(0xFFE6E9F2);
  static const text = Color(0xFF0E1326);
  static const muted = Color(0xFF6A7290);
  static const faint = Color(0xFF9AA1BA);
  static const green = Color(0xFF16A34A);
  static const amber = Color(0xFFF59E0B);
  static const red = Color(0xFFEF4444);
  static const blueSoft = Color(0xFFEDEFFF);

  /// The dark "control" surfaces: the status card, live view, players.
  static const ink = Color(0xFF0B1020);
  static const ink2 = Color(0xFF1A2140);

  static const heroGradient = LinearGradient(
    colors: [accent, violet],
    begin: Alignment.topLeft,
    end: Alignment.bottomRight,
  );

  static const inkGradient = LinearGradient(
    colors: [Color(0xFF1B2246), ink],
    begin: Alignment.topLeft,
    end: Alignment.bottomRight,
  );

  static final softShadow = [
    BoxShadow(
      color: const Color(0xFF1B2250).withValues(alpha: 0.07),
      blurRadius: 20,
      offset: const Offset(0, 6),
    ),
  ];
}

/// [fontFamily] is only for tests; phones use their own system font.
ThemeData buildTheme({String? fontFamily}) {
  final scheme = ColorScheme.fromSeed(
    seedColor: AppColors.accent,
    brightness: Brightness.light,
  ).copyWith(
    primary: AppColors.accent,
    surface: AppColors.card,
    onSurface: AppColors.text,
    error: AppColors.red,
  );
  final base = ThemeData(
      colorScheme: scheme,
      useMaterial3: true,
      brightness: Brightness.light,
      fontFamily: fontFamily);
  final text = base.textTheme
      .apply(bodyColor: AppColors.text, displayColor: AppColors.text);
  final rounded =
      RoundedRectangleBorder(borderRadius: BorderRadius.circular(16));
  return base.copyWith(
    scaffoldBackgroundColor: AppColors.background,
    pageTransitionsTheme: const PageTransitionsTheme(builders: {
      TargetPlatform.android: FadeForwardsPageTransitionsBuilder(),
    }),
    textTheme: text.copyWith(
      displaySmall: text.displaySmall
          ?.copyWith(fontWeight: FontWeight.w800, letterSpacing: -1),
      headlineMedium: text.headlineMedium
          ?.copyWith(fontWeight: FontWeight.w800, letterSpacing: -0.8),
      headlineSmall: text.headlineSmall
          ?.copyWith(fontWeight: FontWeight.w800, letterSpacing: -0.5),
      titleLarge: text.titleLarge
          ?.copyWith(fontWeight: FontWeight.w800, letterSpacing: -0.3),
      titleMedium: text.titleMedium
          ?.copyWith(fontWeight: FontWeight.w700, letterSpacing: -0.1),
      bodySmall: text.bodySmall?.copyWith(color: AppColors.muted),
      labelSmall: text.labelSmall?.copyWith(
          color: AppColors.muted,
          fontWeight: FontWeight.w800,
          letterSpacing: 0.9),
    ),
    appBarTheme: AppBarTheme(
      backgroundColor: AppColors.background,
      surfaceTintColor: Colors.transparent,
      foregroundColor: AppColors.text,
      elevation: 0,
      scrolledUnderElevation: 0,
      centerTitle: false,
      systemOverlayStyle: SystemUiOverlayStyle.dark,
      titleTextStyle: text.titleLarge?.copyWith(
        color: AppColors.text,
        fontSize: 20,
        fontWeight: FontWeight.w800,
        letterSpacing: -0.3,
      ),
    ),
    cardTheme: CardThemeData(
      color: AppColors.card,
      surfaceTintColor: Colors.transparent,
      elevation: 0,
      margin: EdgeInsets.zero,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(22),
        side: const BorderSide(color: AppColors.line),
      ),
    ),
    filledButtonTheme: FilledButtonThemeData(
      style: FilledButton.styleFrom(
        shape: rounded,
        padding: const EdgeInsets.symmetric(horizontal: 18, vertical: 15),
        textStyle: text.labelLarge
            ?.copyWith(fontWeight: FontWeight.w700, fontSize: 15),
      ),
    ),
    outlinedButtonTheme: OutlinedButtonThemeData(
      style: OutlinedButton.styleFrom(
        shape: rounded,
        side: const BorderSide(color: AppColors.line),
        foregroundColor: AppColors.text,
        padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 13),
        textStyle: text.labelLarge?.copyWith(fontWeight: FontWeight.w700),
      ),
    ),
    textButtonTheme: TextButtonThemeData(
      style: TextButton.styleFrom(
        textStyle: text.labelLarge?.copyWith(fontWeight: FontWeight.w700),
      ),
    ),
    inputDecorationTheme: InputDecorationTheme(
      filled: true,
      fillColor: AppColors.background,
      border: OutlineInputBorder(
          borderRadius: BorderRadius.circular(16), borderSide: BorderSide.none),
      enabledBorder: OutlineInputBorder(
        borderRadius: BorderRadius.circular(16),
        borderSide: const BorderSide(color: AppColors.line),
      ),
      focusedBorder: OutlineInputBorder(
        borderRadius: BorderRadius.circular(16),
        borderSide: const BorderSide(color: AppColors.accent, width: 1.6),
      ),
      contentPadding: const EdgeInsets.symmetric(horizontal: 16, vertical: 17),
    ),
    chipTheme: base.chipTheme.copyWith(
      backgroundColor: AppColors.card,
      selectedColor: AppColors.text,
      side: const BorderSide(color: AppColors.line),
      shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(99)),
      labelStyle: text.labelLarge
          ?.copyWith(fontWeight: FontWeight.w700, color: AppColors.text),
      secondaryLabelStyle: text.labelLarge
          ?.copyWith(fontWeight: FontWeight.w700, color: Colors.white),
      checkmarkColor: Colors.white,
    ),
    navigationBarTheme: NavigationBarThemeData(
      backgroundColor: AppColors.card,
      surfaceTintColor: Colors.transparent,
      indicatorColor: AppColors.blueSoft,
      elevation: 0,
      height: 70,
      labelTextStyle: WidgetStateProperty.resolveWith(
        (s) => text.labelMedium?.copyWith(
          fontSize: 12,
          fontWeight: s.contains(WidgetState.selected)
              ? FontWeight.w800
              : FontWeight.w600,
          color: s.contains(WidgetState.selected)
              ? AppColors.accent
              : AppColors.muted,
        ),
      ),
      iconTheme: WidgetStateProperty.resolveWith(
        (s) => IconThemeData(
          color: s.contains(WidgetState.selected)
              ? AppColors.accent
              : AppColors.muted,
        ),
      ),
    ),
    bottomSheetTheme: const BottomSheetThemeData(
      backgroundColor: AppColors.card,
      surfaceTintColor: Colors.transparent,
      showDragHandle: true,
      shape: RoundedRectangleBorder(
          borderRadius: BorderRadius.vertical(top: Radius.circular(28))),
    ),
    snackBarTheme: SnackBarThemeData(
      behavior: SnackBarBehavior.floating,
      backgroundColor: AppColors.ink,
      actionTextColor: const Color(0xFFA5ACFF),
      shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(16)),
    ),
    dialogTheme: DialogThemeData(
      backgroundColor: AppColors.card,
      surfaceTintColor: Colors.transparent,
      shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(28)),
    ),
    dividerTheme: const DividerThemeData(color: AppColors.line, space: 1),
    progressIndicatorTheme: const ProgressIndicatorThemeData(
      color: AppColors.accent,
      linearTrackColor: AppColors.line,
    ),
  );
}

/// A small rounded label with a coloured dot or icon.
class Pill extends StatelessWidget {
  const Pill(
      {super.key,
      required this.label,
      required this.color,
      this.icon,
      this.solid = false,
      this.pulse = false});
  final String label;
  final Color color;
  final IconData? icon;

  /// White text on the colour, for use over pictures.
  final bool solid;

  /// Makes the dot pulse, for something happening right now.
  final bool pulse;

  @override
  Widget build(BuildContext context) {
    final fg = solid ? Colors.white : color;
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 4),
      decoration: BoxDecoration(
        color: solid ? color : color.withValues(alpha: 0.12),
        borderRadius: BorderRadius.circular(99),
      ),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          if (icon != null)
            Icon(icon, size: 13, color: fg)
          else if (pulse)
            PulseDot(color: fg, size: 7)
          else
            Container(
              width: 7,
              height: 7,
              decoration: BoxDecoration(color: fg, shape: BoxShape.circle),
            ),
          const SizedBox(width: 5),
          Flexible(
            child: Text(label,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: TextStyle(
                    color: fg, fontSize: 12, fontWeight: FontWeight.w800)),
          ),
        ],
      ),
    );
  }
}

/// A dot that softly pulses, like a recording light.
class PulseDot extends StatefulWidget {
  const PulseDot({super.key, required this.color, this.size = 8});
  final Color color;
  final double size;

  @override
  State<PulseDot> createState() => _PulseDotState();
}

class _PulseDotState extends State<PulseDot>
    with SingleTickerProviderStateMixin {
  late final _c = AnimationController(
      vsync: this, duration: const Duration(milliseconds: 1400))
    ..repeat();

  @override
  void dispose() {
    _c.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.size;
    return SizedBox(
      width: s,
      height: s,
      child: AnimatedBuilder(
        animation: _c,
        builder: (_, __) => Stack(
          clipBehavior: Clip.none,
          alignment: Alignment.center,
          children: [
            Transform.scale(
              scale: 1 + _c.value * 1.4,
              child: Container(
                width: s,
                height: s,
                decoration: BoxDecoration(
                  color: widget.color.withValues(alpha: 0.45 * (1 - _c.value)),
                  shape: BoxShape.circle,
                ),
              ),
            ),
            Container(
              width: s,
              height: s,
              decoration:
                  BoxDecoration(color: widget.color, shape: BoxShape.circle),
            ),
          ],
        ),
      ),
    );
  }
}

/// A round tinted icon, used at the start of rows.
class IconBubble extends StatelessWidget {
  const IconBubble(
      {super.key, required this.icon, required this.color, this.size = 42});
  final IconData icon;
  final Color color;
  final double size;

  @override
  Widget build(BuildContext context) => Container(
        width: size,
        height: size,
        decoration: BoxDecoration(
          color: color.withValues(alpha: 0.12),
          borderRadius: BorderRadius.circular(size / 3),
        ),
        child: Icon(icon, color: color, size: size * 0.5),
      );
}

/// A white card with a soft shadow and no border.
class SoftCard extends StatelessWidget {
  const SoftCard(
      {super.key,
      required this.child,
      this.padding = const EdgeInsets.all(16),
      this.onTap,
      this.radius = 22});
  final Widget child;
  final EdgeInsets padding;
  final VoidCallback? onTap;
  final double radius;

  @override
  Widget build(BuildContext context) {
    final body = DecoratedBox(
      decoration: BoxDecoration(
        borderRadius: BorderRadius.circular(radius),
        boxShadow: AppColors.softShadow,
      ),
      // A Material, so list tiles inside show their ripples.
      child: Material(
        color: AppColors.card,
        borderRadius: BorderRadius.circular(radius),
        clipBehavior: Clip.antiAlias,
        child: Padding(padding: padding, child: child),
      ),
    );
    return onTap == null ? body : Press(onTap: onTap, child: body);
  }
}

/// Makes its child shrink a little while pressed, with a light tap feel.
class Press extends StatefulWidget {
  const Press({super.key, required this.child, this.onTap, this.onLongPress});
  final Widget child;
  final VoidCallback? onTap;
  final VoidCallback? onLongPress;

  @override
  State<Press> createState() => _PressState();
}

class _PressState extends State<Press> {
  bool _down = false;

  void _set(bool v) {
    if (_down != v) setState(() => _down = v);
  }

  @override
  Widget build(BuildContext context) => GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTapDown: (_) => _set(true),
        onTapUp: (_) => _set(false),
        onTapCancel: () => _set(false),
        onTap: widget.onTap == null
            ? null
            : () {
                HapticFeedback.selectionClick();
                widget.onTap!();
              },
        onLongPress: widget.onLongPress == null
            ? null
            : () {
                _set(false);
                HapticFeedback.mediumImpact();
                widget.onLongPress!();
              },
        child: AnimatedScale(
          scale: _down ? 0.97 : 1,
          duration: const Duration(milliseconds: 120),
          curve: Curves.easeOut,
          child: widget.child,
        ),
      );
}

/// Fades and slides its child in, a little later for each [index], so lists
/// appear one row after another.
class FadeIn extends StatelessWidget {
  const FadeIn({super.key, required this.child, this.index = 0});
  final Widget child;
  final int index;

  @override
  Widget build(BuildContext context) => TweenAnimationBuilder<double>(
        tween: Tween(begin: 0, end: 1),
        duration: Duration(milliseconds: 380 + 60 * index.clamp(0, 8)),
        curve: Curves.easeOutCubic,
        builder: (_, v, child) => Opacity(
          opacity: v,
          child: Transform.translate(
              offset: Offset(0, 14 * (1 - v)), child: child),
        ),
        child: child,
      );
}

/// A grey placeholder that shimmers while something loads.
class Skeleton extends StatefulWidget {
  const Skeleton({super.key, this.width, this.height = 16, this.radius = 12});
  final double? width;
  final double height;
  final double radius;

  @override
  State<Skeleton> createState() => _SkeletonState();
}

class _SkeletonState extends State<Skeleton>
    with SingleTickerProviderStateMixin {
  late final _c = AnimationController(
      vsync: this, duration: const Duration(milliseconds: 1300))
    ..repeat();

  @override
  void dispose() {
    _c.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => AnimatedBuilder(
        animation: _c,
        builder: (_, __) => Container(
          width: widget.width,
          height: widget.height,
          decoration: BoxDecoration(
            borderRadius: BorderRadius.circular(widget.radius),
            gradient: LinearGradient(
              begin: Alignment(-1.5 + 3 * _c.value, 0),
              end: Alignment(-0.5 + 3 * _c.value, 0),
              colors: const [
                Color(0xFFE9ECF4),
                Color(0xFFF6F7FB),
                Color(0xFFE9ECF4)
              ],
            ),
          ),
        ),
      );
}

/// A heading above a group, with an optional action on the right.
class SectionTitle extends StatelessWidget {
  const SectionTitle(this.title, {super.key, this.trailing});
  final String title;
  final Widget? trailing;

  @override
  Widget build(BuildContext context) => Padding(
        padding: const EdgeInsets.fromLTRB(4, 0, 0, 10),
        child: Row(
          children: [
            Expanded(
                child:
                    Text(title, style: Theme.of(context).textTheme.titleLarge)),
            if (trailing != null) trailing!,
          ],
        ),
      );
}

/// A friendly empty state: a big soft icon, a line, and a hint.
class EmptyState extends StatelessWidget {
  const EmptyState(
      {super.key, required this.icon, required this.title, this.hint});
  final IconData icon;
  final String title;
  final String? hint;

  @override
  Widget build(BuildContext context) {
    final t = Theme.of(context).textTheme;
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 48, horizontal: 32),
      child: Column(
        children: [
          Container(
            width: 76,
            height: 76,
            decoration: const BoxDecoration(
                color: AppColors.blueSoft, shape: BoxShape.circle),
            child: Icon(icon, size: 36, color: AppColors.accent),
          ),
          const SizedBox(height: 16),
          Text(title, textAlign: TextAlign.center, style: t.titleMedium),
          if (hint != null) ...[
            const SizedBox(height: 6),
            Text(hint!,
                textAlign: TextAlign.center,
                style: t.bodyMedium?.copyWith(color: AppColors.muted)),
          ],
        ],
      ),
    );
  }
}

/// A row of choice chips that scrolls sideways.
class ChipRow<T> extends StatelessWidget {
  const ChipRow({
    super.key,
    required this.items,
    required this.selected,
    required this.label,
    required this.onSelected,
    this.icon,
  });
  final List<T> items;
  final T selected;
  final String Function(T) label;
  final IconData? Function(T)? icon;
  final ValueChanged<T> onSelected;

  @override
  Widget build(BuildContext context) => SizedBox(
        height: 44,
        child: ListView.separated(
          padding: const EdgeInsets.symmetric(horizontal: 16),
          scrollDirection: Axis.horizontal,
          itemCount: items.length,
          separatorBuilder: (_, __) => const SizedBox(width: 8),
          itemBuilder: (_, i) {
            final it = items[i];
            final on = it == selected;
            final ic = icon?.call(it);
            return ChoiceChip(
              avatar: ic == null
                  ? null
                  : Icon(ic,
                      size: 16, color: on ? Colors.white : AppColors.muted),
              label: Text(label(it)),
              selected: on,
              showCheckmark: false,
              onSelected: (_) {
                HapticFeedback.selectionClick();
                onSelected(it);
              },
            );
          },
        ),
      );
}

/// Shows a short message at the bottom of the screen.
void toast(BuildContext context, String text,
    {String? action, VoidCallback? onAction}) {
  final m = ScaffoldMessenger.of(context);
  m.hideCurrentSnackBar();
  m.showSnackBar(SnackBar(
    content: Text(text),
    action: action == null
        ? null
        : SnackBarAction(label: action, onPressed: onAction ?? () {}),
  ));
}

/// What a clip's backup state looks like.
({String label, IconData icon, Color color})? backupLook(String? state) =>
    switch (state) {
      'done' => (
          label: 'Backed up',
          icon: Icons.cloud_done_rounded,
          color: AppColors.green
        ),
      'waiting' => (
          label: 'Uploading soon',
          icon: Icons.cloud_upload_rounded,
          color: AppColors.accent
        ),
      'failed' => (
          label: 'Upload failed',
          icon: Icons.cloud_off_rounded,
          color: AppColors.red
        ),
      _ => null,
    };
