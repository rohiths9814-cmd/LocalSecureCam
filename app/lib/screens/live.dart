import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:video_player/video_player.dart';

import '../api.dart';
import '../format.dart';
import '../theme.dart';

/// Plays a video from the recorder (live HLS or a recorded clip), sending
/// the session cookie with each request. Tap the picture to show or hide
/// the controls; they hide on their own while it plays.
class VideoView extends StatefulWidget {
  const VideoView({
    super.key,
    required this.api,
    required this.uri,
    this.live = false,
    this.caption,
    this.onClose,
    this.placeholder,
    this.startAt = Duration.zero,
    this.fullscreen = false,
  });
  final Api api;
  final Uri uri;
  final bool live;

  /// Shown in the control bar, e.g. the clip's times.
  final String? caption;

  /// Shows a close button when set.
  final VoidCallback? onClose;

  /// Shown until the first frame arrives, e.g. the newest still picture.
  final Widget? placeholder;

  /// Where a recorded clip starts playing.
  final Duration startAt;

  /// True inside the full-screen page, which shows an exit button instead.
  final bool fullscreen;

  @override
  State<VideoView> createState() => _VideoViewState();
}

class _VideoViewState extends State<VideoView> {
  VideoPlayerController? _c;
  String? _error;
  bool _controls = true;
  Timer? _hide;

  @override
  void initState() {
    super.initState();
    _open();
  }

  @override
  void didUpdateWidget(VideoView old) {
    super.didUpdateWidget(old);
    if (old.uri != widget.uri) _open();
  }

  // Called from initState and didUpdateWidget, which both rebuild afterwards.
  Future<void> _open() async {
    final old = _c;
    _c = null;
    _error = null;
    final opening = widget.uri;
    await old?.dispose();
    final Uri uri;
    try {
      uri = await widget.api.playable(opening);
    } catch (_) {
      if (mounted) {
        setState(() => _error = "The video couldn't be opened on this phone.");
      }
      return;
    }
    // Another clip was picked, or the screen closed, in the meantime.
    if (!mounted || widget.uri != opening) return;
    final c = VideoPlayerController.networkUrl(
      uri,
      formatHint: widget.live ? VideoFormat.hls : null,
    );
    _c = c;
    try {
      await c.initialize();
      c.addListener(() {
        if (mounted && _c == c) setState(() {});
      });
      if (widget.startAt > Duration.zero) await c.seekTo(widget.startAt);
      await c.play();
      if (mounted) setState(() {});
      _scheduleHide();
    } catch (_) {
      if (mounted && _c == c) {
        setState(() => _error = widget.live
            ? 'Live view is not available. It starts once the camera is recording.'
            : "This clip couldn't be played.");
      }
    }
  }

  void _scheduleHide() {
    _hide?.cancel();
    _hide = Timer(const Duration(seconds: 3), () {
      if (mounted && (_c?.value.isPlaying ?? false)) {
        setState(() => _controls = false);
      }
    });
  }

  void _toggleControls() {
    setState(() => _controls = !_controls);
    if (_controls) _scheduleHide();
  }

  Future<void> _playPause() async {
    final c = _c;
    if (c == null) return;
    HapticFeedback.selectionClick();
    c.value.isPlaying ? await c.pause() : await c.play();
    _scheduleHide();
    if (mounted) setState(() {});
  }

  Future<void> _skip(int seconds) async {
    final c = _c;
    if (c == null) return;
    HapticFeedback.selectionClick();
    await c.seekTo(c.value.position + Duration(seconds: seconds));
    _scheduleHide();
  }

  Future<void> _openFullscreen() async {
    final c = _c;
    final at = c?.value.position ?? Duration.zero;
    await c?.pause();
    if (!mounted) return;
    await Navigator.of(context).push(PageRouteBuilder(
      opaque: true,
      pageBuilder: (_, __, ___) => _FullscreenVideo(
        api: widget.api,
        uri: widget.uri,
        live: widget.live,
        startAt: widget.live ? Duration.zero : at,
      ),
      transitionsBuilder: (_, a, __, child) =>
          FadeTransition(opacity: a, child: child),
    ));
    if (mounted && widget.live) await _c?.play();
  }

  @override
  void dispose() {
    _hide?.cancel();
    _c?.dispose();
    super.dispose();
  }

  String _fmt(Duration d) =>
      '${d.inMinutes.toString().padLeft(2, '0')}:${(d.inSeconds % 60).toString().padLeft(2, '0')}';

  Widget _round(IconData icon, VoidCallback onTap, {double size = 26}) =>
      Material(
        color: Colors.black.withValues(alpha: 0.35),
        shape: const CircleBorder(),
        child: IconButton(
          color: Colors.white,
          iconSize: size,
          onPressed: onTap,
          icon: Icon(icon),
        ),
      );

  @override
  Widget build(BuildContext context) {
    final c = _c;
    final ready = c != null && c.value.isInitialized && _error == null;
    final v = c?.value;
    final ratio = ready && v!.aspectRatio > 0 ? v.aspectRatio : 16 / 9;

    final picture = Stack(
      fit: StackFit.expand,
      children: [
        if (widget.placeholder != null)
          AnimatedOpacity(
            opacity: ready ? 0 : 1,
            duration: const Duration(milliseconds: 300),
            child: widget.placeholder,
          ),
        if (ready)
          FittedBox(
            fit: BoxFit.contain,
            child: SizedBox(
              width: v!.size.width,
              height: v.size.height,
              child: VideoPlayer(c),
            ),
          ),
        if (!ready && _error == null)
          const Center(
            child: SizedBox(
              width: 34,
              height: 34,
              child: CircularProgressIndicator(
                  color: Colors.white, strokeWidth: 3),
            ),
          ),
        if (_error != null)
          Container(
            color: Colors.black54,
            padding: const EdgeInsets.all(20),
            child: Column(
              mainAxisAlignment: MainAxisAlignment.center,
              children: [
                const Icon(Icons.videocam_off_rounded,
                    color: Colors.white70, size: 34),
                const SizedBox(height: 10),
                Text(_error!,
                    textAlign: TextAlign.center,
                    style: const TextStyle(color: Colors.white)),
                const SizedBox(height: 12),
                FilledButton.tonalIcon(
                  onPressed: () => setState(() => _open()),
                  icon: const Icon(Icons.refresh_rounded),
                  label: const Text('Try again'),
                ),
              ],
            ),
          ),
        if (widget.live)
          const Positioned(
            top: 12,
            left: 12,
            child: Pill(
                label: 'LIVE', color: AppColors.red, solid: true, pulse: true),
          ),
        if (ready)
          Positioned.fill(
            child: GestureDetector(
              behavior: HitTestBehavior.opaque,
              onTap: _toggleControls,
              onDoubleTap: widget.fullscreen ? null : _openFullscreen,
              child: AnimatedOpacity(
                opacity: _controls ? 1 : 0,
                duration: const Duration(milliseconds: 200),
                child: IgnorePointer(
                  ignoring: !_controls,
                  child: DecoratedBox(
                    decoration: const BoxDecoration(
                      gradient: LinearGradient(
                        begin: Alignment.topCenter,
                        end: Alignment.bottomCenter,
                        colors: [
                          Colors.transparent,
                          Colors.transparent,
                          Color(0xAA000000)
                        ],
                      ),
                    ),
                    child: Stack(
                      children: [
                        Center(
                          child: Row(
                            mainAxisSize: MainAxisSize.min,
                            children: [
                              if (!widget.live) ...[
                                _round(
                                    Icons.replay_10_rounded, () => _skip(-10)),
                                const SizedBox(width: 18),
                              ],
                              _round(
                                  v!.isPlaying
                                      ? Icons.pause_rounded
                                      : Icons.play_arrow_rounded,
                                  _playPause,
                                  size: 40),
                              if (!widget.live) ...[
                                const SizedBox(width: 18),
                                _round(
                                    Icons.forward_10_rounded, () => _skip(10)),
                              ],
                            ],
                          ),
                        ),
                        if (widget.onClose != null)
                          Positioned(
                            top: 4,
                            right: 4,
                            child: IconButton(
                              color: Colors.white,
                              tooltip: 'Close',
                              icon: const Icon(Icons.close_rounded),
                              onPressed: widget.onClose,
                            ),
                          ),
                        Positioned(
                          left: 0,
                          right: 0,
                          bottom: 0,
                          child: Column(
                            mainAxisSize: MainAxisSize.min,
                            children: [
                              if (!widget.live)
                                VideoProgressIndicator(
                                  c,
                                  allowScrubbing: true,
                                  padding:
                                      const EdgeInsets.fromLTRB(14, 8, 14, 0),
                                  colors: const VideoProgressColors(
                                    playedColor: Colors.white,
                                    bufferedColor: Colors.white38,
                                    backgroundColor: Colors.white24,
                                  ),
                                ),
                              Row(
                                children: [
                                  IconButton(
                                    color: Colors.white,
                                    tooltip: v.volume > 0 ? 'Mute' : 'Unmute',
                                    icon: Icon(v.volume > 0
                                        ? Icons.volume_up_rounded
                                        : Icons.volume_off_rounded),
                                    onPressed: () async {
                                      await c.setVolume(v.volume > 0 ? 0 : 1);
                                      _scheduleHide();
                                    },
                                  ),
                                  if (!widget.live)
                                    Text(
                                        '${_fmt(v.position)} / ${_fmt(v.duration)}',
                                        style: const TextStyle(
                                            color: Colors.white,
                                            fontSize: 12,
                                            fontFeatures: [
                                              FontFeature.tabularFigures()
                                            ])),
                                  const Spacer(),
                                  if (widget.caption != null)
                                    Text(widget.caption!,
                                        style: const TextStyle(
                                            color: Colors.white,
                                            fontWeight: FontWeight.w700)),
                                  IconButton(
                                    color: Colors.white,
                                    tooltip: widget.fullscreen
                                        ? 'Exit full screen'
                                        : 'Full screen',
                                    icon: Icon(widget.fullscreen
                                        ? Icons.fullscreen_exit_rounded
                                        : Icons.fullscreen_rounded),
                                    onPressed: widget.fullscreen
                                        ? () => Navigator.of(context).pop()
                                        : _openFullscreen,
                                  ),
                                ],
                              ),
                            ],
                          ),
                        ),
                      ],
                    ),
                  ),
                ),
              ),
            ),
          ),
      ],
    );

    if (widget.fullscreen) {
      return ColoredBox(color: Colors.black, child: picture);
    }
    return ClipRRect(
      borderRadius: BorderRadius.circular(22),
      child: ColoredBox(
        color: AppColors.ink,
        child: AspectRatio(aspectRatio: ratio, child: picture),
      ),
    );
  }
}

/// The same video, edge to edge in landscape.
class _FullscreenVideo extends StatefulWidget {
  const _FullscreenVideo(
      {required this.api,
      required this.uri,
      required this.live,
      required this.startAt});
  final Api api;
  final Uri uri;
  final bool live;
  final Duration startAt;

  @override
  State<_FullscreenVideo> createState() => _FullscreenVideoState();
}

class _FullscreenVideoState extends State<_FullscreenVideo> {
  @override
  void initState() {
    super.initState();
    SystemChrome.setEnabledSystemUIMode(SystemUiMode.immersiveSticky);
    SystemChrome.setPreferredOrientations([
      DeviceOrientation.landscapeLeft,
      DeviceOrientation.landscapeRight,
    ]);
  }

  @override
  void dispose() {
    SystemChrome.setEnabledSystemUIMode(SystemUiMode.edgeToEdge);
    SystemChrome.setPreferredOrientations([]);
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => Scaffold(
        backgroundColor: Colors.black,
        body: VideoView(
          api: widget.api,
          uri: widget.uri,
          live: widget.live,
          startAt: widget.startAt,
          fullscreen: true,
        ),
      );
}

/// Live view: swipe left and right between cameras.
class LiveScreen extends StatefulWidget {
  const LiveScreen({
    super.key,
    required this.api,
    required this.cameras,
    required this.initial,
    this.thumbs = const {},
    this.onClips,
  });
  final Api api;
  final List<Camera> cameras;
  final int initial;

  /// The newest still picture of each camera, shown while live view starts.
  final Map<String, Uri> thumbs;

  final ValueChanged<Camera>? onClips;

  @override
  State<LiveScreen> createState() => _LiveScreenState();
}

class _LiveScreenState extends State<LiveScreen> {
  late int _index = widget.initial.clamp(0, widget.cameras.length - 1);
  late final _pages = PageController(initialPage: _index);

  @override
  void dispose() {
    _pages.dispose();
    super.dispose();
  }

  Widget _still(Camera c) {
    final uri = widget.thumbs[c.id];
    return uri == null
        ? const ColoredBox(color: AppColors.ink)
        : Image(
            image: widget.api.image(uri),
            fit: BoxFit.cover,
            errorBuilder: (_, __, ___) =>
                const ColoredBox(color: AppColors.ink));
  }

  @override
  Widget build(BuildContext context) {
    final cams = widget.cameras;
    final cam = cams[_index];
    return AnnotatedRegion<SystemUiOverlayStyle>(
      value: SystemUiOverlayStyle.light,
      child: Scaffold(
        backgroundColor: AppColors.ink,
        appBar: AppBar(
          backgroundColor: AppColors.ink,
          foregroundColor: Colors.white,
          systemOverlayStyle: SystemUiOverlayStyle.light,
          titleSpacing: 0,
          title: AnimatedSwitcher(
            duration: const Duration(milliseconds: 200),
            child: Column(
              key: ValueKey(cam.id),
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(cam.name,
                    style: const TextStyle(
                        color: Colors.white,
                        fontWeight: FontWeight.w800,
                        fontSize: 20)),
                Text(statusText[cam.status] ?? cam.status,
                    style: TextStyle(
                        color: statusColor(cam.status), fontSize: 13)),
              ],
            ),
          ),
        ),
        body: ListView(
          padding: EdgeInsets.zero,
          children: [
            const SizedBox(height: 8),
            SizedBox(
              height: MediaQuery.of(context).size.width * 9 / 16 + 8,
              child: PageView.builder(
                controller: _pages,
                itemCount: cams.length,
                onPageChanged: (i) {
                  HapticFeedback.selectionClick();
                  setState(() => _index = i);
                },
                itemBuilder: (_, i) {
                  final c = cams[i];
                  return Padding(
                    padding: const EdgeInsets.symmetric(horizontal: 12),
                    child: Hero(
                      tag: 'cam-${c.id}',
                      child: i == _index
                          ? VideoView(
                              key: ValueKey(c.id),
                              api: widget.api,
                              uri: widget.api.liveUri(c.id),
                              live: true,
                              placeholder: _still(c),
                            )
                          : ClipRRect(
                              borderRadius: BorderRadius.circular(22),
                              child: AspectRatio(
                                  aspectRatio: 16 / 9, child: _still(c)),
                            ),
                    ),
                  );
                },
              ),
            ),
            if (cams.length > 1) ...[
              const SizedBox(height: 14),
              Row(
                mainAxisAlignment: MainAxisAlignment.center,
                children: [
                  for (var i = 0; i < cams.length; i++)
                    AnimatedContainer(
                      duration: const Duration(milliseconds: 250),
                      margin: const EdgeInsets.symmetric(horizontal: 3),
                      width: i == _index ? 22 : 7,
                      height: 7,
                      decoration: BoxDecoration(
                        color: i == _index ? Colors.white : Colors.white24,
                        borderRadius: BorderRadius.circular(99),
                      ),
                    ),
                ],
              ),
            ],
            const SizedBox(height: 22),
            Padding(
              padding: const EdgeInsets.symmetric(horizontal: 16),
              child: Row(
                children: [
                  if (widget.onClips != null)
                    Expanded(
                      child: _DarkAction(
                        icon: Icons.history_rounded,
                        label: 'Recordings',
                        onTap: () => widget.onClips!(cam),
                      ),
                    ),
                  if (widget.onClips != null) const SizedBox(width: 10),
                  Expanded(
                    child: _DarkAction(
                      icon: Icons.skip_next_rounded,
                      label: cams.length > 1 ? 'Next camera' : 'One camera',
                      onTap: cams.length > 1
                          ? () => _pages.animateToPage(
                                (_index + 1) % cams.length,
                                duration: const Duration(milliseconds: 350),
                                curve: Curves.easeOutCubic,
                              )
                          : null,
                    ),
                  ),
                ],
              ),
            ),
            if (cams.length > 1) ...[
              const SizedBox(height: 26),
              const Padding(
                padding: EdgeInsets.symmetric(horizontal: 20),
                child: Align(
                  alignment: Alignment.centerLeft,
                  child: Text('ALL CAMERAS',
                      style: TextStyle(
                          color: Colors.white54,
                          fontSize: 11,
                          fontWeight: FontWeight.w800,
                          letterSpacing: 0.9)),
                ),
              ),
              const SizedBox(height: 10),
              SizedBox(
                height: 100,
                child: ListView.separated(
                  padding: const EdgeInsets.symmetric(horizontal: 16),
                  scrollDirection: Axis.horizontal,
                  itemCount: cams.length,
                  separatorBuilder: (_, __) => const SizedBox(width: 10),
                  itemBuilder: (_, i) {
                    final c = cams[i];
                    final on = i == _index;
                    return Press(
                      onTap: () => _pages.animateToPage(i,
                          duration: const Duration(milliseconds: 350),
                          curve: Curves.easeOutCubic),
                      child: AnimatedContainer(
                        duration: const Duration(milliseconds: 200),
                        width: 150,
                        decoration: BoxDecoration(
                          borderRadius: BorderRadius.circular(18),
                          border: Border.all(
                              color: on ? Colors.white : Colors.transparent,
                              width: 2),
                        ),
                        child: ClipRRect(
                          borderRadius: BorderRadius.circular(16),
                          child: Stack(
                            fit: StackFit.expand,
                            children: [
                              _still(c),
                              const DecoratedBox(
                                decoration: BoxDecoration(
                                  gradient: LinearGradient(
                                    begin: Alignment.topCenter,
                                    end: Alignment.bottomCenter,
                                    colors: [
                                      Colors.transparent,
                                      Color(0xCC000000)
                                    ],
                                  ),
                                ),
                              ),
                              Positioned(
                                left: 10,
                                right: 10,
                                bottom: 8,
                                child: Row(
                                  children: [
                                    Container(
                                      width: 7,
                                      height: 7,
                                      decoration: BoxDecoration(
                                          color: statusColor(c.status),
                                          shape: BoxShape.circle),
                                    ),
                                    const SizedBox(width: 6),
                                    Expanded(
                                      child: Text(c.name,
                                          maxLines: 1,
                                          overflow: TextOverflow.ellipsis,
                                          style: const TextStyle(
                                              color: Colors.white,
                                              fontWeight: FontWeight.w700)),
                                    ),
                                  ],
                                ),
                              ),
                            ],
                          ),
                        ),
                      ),
                    );
                  },
                ),
              ),
            ],
            Padding(
              padding: const EdgeInsets.fromLTRB(24, 36, 24, 24),
              child: Text(
                'Live view runs a few seconds behind. Double-tap the picture for full screen. Recording carries on whether or not you watch.',
                textAlign: TextAlign.center,
                style: TextStyle(
                    color: Colors.white.withValues(alpha: 0.5), fontSize: 13),
              ),
            ),
          ],
        ),
      ),
    );
  }
}

class _DarkAction extends StatelessWidget {
  const _DarkAction({required this.icon, required this.label, this.onTap});
  final IconData icon;
  final String label;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) => Press(
        onTap: onTap,
        child: Container(
          padding: const EdgeInsets.symmetric(vertical: 16),
          decoration: BoxDecoration(
            color: Colors.white.withValues(alpha: 0.07),
            borderRadius: BorderRadius.circular(20),
            border: Border.all(color: Colors.white.withValues(alpha: 0.08)),
          ),
          child: Column(
            children: [
              Icon(icon, color: onTap == null ? Colors.white30 : Colors.white),
              const SizedBox(height: 6),
              Text(label,
                  style: TextStyle(
                      color: onTap == null ? Colors.white30 : Colors.white,
                      fontWeight: FontWeight.w700)),
            ],
          ),
        ),
      );
}
