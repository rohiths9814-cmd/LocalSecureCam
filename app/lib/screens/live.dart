import 'package:flutter/material.dart';
import 'package:video_player/video_player.dart';

import '../api.dart';
import '../theme.dart';
import 'recordings.dart';

/// Plays a video from the recorder (live HLS or a recorded clip), sending
/// the session cookie with each request.
class VideoView extends StatefulWidget {
  const VideoView({
    super.key,
    required this.api,
    required this.uri,
    this.live = false,
    this.caption,
    this.onClose,
  });
  final Api api;
  final Uri uri;
  final bool live;

  /// Shown in the control bar, e.g. the clip's times.
  final String? caption;

  /// Shows a close button when set.
  final VoidCallback? onClose;

  @override
  State<VideoView> createState() => _VideoViewState();
}

class _VideoViewState extends State<VideoView> {
  VideoPlayerController? _c;
  String? _error;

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
    final c = VideoPlayerController.networkUrl(
      widget.uri,
      httpHeaders: widget.api.mediaHeaders,
      formatHint: widget.live ? VideoFormat.hls : null,
    );
    _c = c;
    _error = null;
    await old?.dispose();
    try {
      await c.initialize();
      c.addListener(() {
        if (mounted && _c == c) setState(() {});
      });
      await c.play();
      if (mounted) setState(() {});
    } catch (_) {
      if (mounted && _c == c) {
        setState(() => _error = widget.live
            ? 'Live view is not available. It starts once the camera is recording.'
            : "This clip couldn't be played.");
      }
    }
  }

  @override
  void dispose() {
    _c?.dispose();
    super.dispose();
  }

  String _fmt(Duration d) =>
      '${d.inMinutes.toString().padLeft(2, '0')}:${(d.inSeconds % 60).toString().padLeft(2, '0')}';

  @override
  Widget build(BuildContext context) {
    final c = _c;
    Widget body;
    if (_error != null) {
      body = AspectRatio(
        aspectRatio: 16 / 9,
        child: Center(
          child: Padding(
            padding: const EdgeInsets.all(20),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                const Icon(Icons.videocam_off_rounded,
                    color: Colors.white54, size: 36),
                const SizedBox(height: 10),
                Text(_error!,
                    textAlign: TextAlign.center,
                    style: const TextStyle(color: Colors.white70)),
                const SizedBox(height: 10),
                TextButton.icon(
                  onPressed: () => setState(() => _open()),
                  icon: const Icon(Icons.refresh_rounded),
                  label: const Text('Try again'),
                  style: TextButton.styleFrom(foregroundColor: Colors.white),
                ),
              ],
            ),
          ),
        ),
      );
    } else if (c == null || !c.value.isInitialized) {
      body = const AspectRatio(
        aspectRatio: 16 / 9,
        child: Center(child: CircularProgressIndicator(color: Colors.white)),
      );
    } else {
      final v = c.value;
      body = Column(
        children: [
          AspectRatio(
            aspectRatio: v.aspectRatio,
            child: Stack(
              fit: StackFit.expand,
              children: [
                VideoPlayer(c),
                if (widget.live)
                  const Positioned(
                    top: 12,
                    left: 12,
                    child:
                        Pill(label: 'LIVE', color: AppColors.red, solid: true),
                  ),
              ],
            ),
          ),
          if (!widget.live)
            VideoProgressIndicator(
              c,
              allowScrubbing: true,
              padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
              colors: const VideoProgressColors(
                playedColor: AppColors.accent,
                bufferedColor: Colors.white24,
                backgroundColor: Colors.white12,
              ),
            ),
          Padding(
            padding: const EdgeInsets.fromLTRB(6, 0, 6, 4),
            child: Row(
              children: [
                IconButton(
                  color: Colors.white,
                  icon: Icon(
                      v.isPlaying
                          ? Icons.pause_rounded
                          : Icons.play_arrow_rounded,
                      size: 30),
                  onPressed: () async {
                    v.isPlaying ? await c.pause() : await c.play();
                    if (mounted) setState(() {});
                  },
                ),
                IconButton(
                  color: Colors.white,
                  icon: Icon(v.volume > 0
                      ? Icons.volume_up_rounded
                      : Icons.volume_off_rounded),
                  onPressed: () async {
                    await c.setVolume(v.volume > 0 ? 0 : 1);
                    if (mounted) setState(() {});
                  },
                ),
                if (!widget.live)
                  Text('${_fmt(v.position)} / ${_fmt(v.duration)}',
                      style:
                          const TextStyle(color: Colors.white70, fontSize: 12)),
                const Spacer(),
                if (widget.caption != null)
                  Text(widget.caption!,
                      style: const TextStyle(
                          color: Colors.white, fontWeight: FontWeight.w700)),
                if (widget.onClose != null)
                  IconButton(
                    color: Colors.white70,
                    tooltip: 'Close',
                    icon: const Icon(Icons.close_rounded),
                    onPressed: widget.onClose,
                  ),
              ],
            ),
          ),
        ],
      );
    }
    return ClipRRect(
      borderRadius: BorderRadius.circular(20),
      child: ColoredBox(color: const Color(0xFF0E1222), child: body),
    );
  }
}

class LiveScreen extends StatelessWidget {
  const LiveScreen({super.key, required this.api, required this.camera});
  final Api api;
  final Camera camera;

  @override
  Widget build(BuildContext context) {
    final t = Theme.of(context).textTheme;
    return Scaffold(
      appBar: AppBar(
        title: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(camera.name),
            Text('Live view', style: t.bodySmall),
          ],
        ),
      ),
      body: ListView(
        padding: const EdgeInsets.fromLTRB(16, 0, 16, 24),
        children: [
          VideoView(api: api, uri: api.liveUri(camera.id), live: true),
          const SizedBox(height: 16),
          Card(
            child: Padding(
              padding: const EdgeInsets.all(14),
              child: Row(
                children: [
                  const IconBubble(
                      icon: Icons.info_outline_rounded,
                      color: AppColors.accent),
                  const SizedBox(width: 12),
                  Expanded(
                    child: Text(
                      'Live view runs a few seconds behind. Recording carries on whether or not you watch.',
                      style: t.bodyMedium?.copyWith(color: AppColors.muted),
                    ),
                  ),
                ],
              ),
            ),
          ),
          const SizedBox(height: 16),
          FilledButton.icon(
            icon: const Icon(Icons.video_library_rounded),
            label: const Text('See recordings'),
            onPressed: () => Navigator.of(context).push(MaterialPageRoute(
              builder: (_) => RecordingsScreen(api: api, camera: camera),
            )),
          ),
        ],
      ),
    );
  }
}
