import 'package:flutter/material.dart';
import 'package:video_player/video_player.dart';

import '../api.dart';
import 'recordings.dart';

/// Plays a video from the recorder (live HLS or a recorded clip), sending
/// the session cookie with each request.
class VideoView extends StatefulWidget {
  const VideoView({super.key, required this.api, required this.uri, this.live = false});
  final Api api;
  final Uri uri;
  final bool live;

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

  @override
  Widget build(BuildContext context) {
    final c = _c;
    if (_error != null) {
      return AspectRatio(
        aspectRatio: 16 / 9,
        child: Center(child: Padding(padding: const EdgeInsets.all(16), child: Text(_error!))),
      );
    }
    if (c == null || !c.value.isInitialized) {
      return const AspectRatio(
        aspectRatio: 16 / 9,
        child: Center(child: CircularProgressIndicator()),
      );
    }
    return Column(
      children: [
        AspectRatio(aspectRatio: c.value.aspectRatio, child: VideoPlayer(c)),
        if (!widget.live) VideoProgressIndicator(c, allowScrubbing: true),
        Row(
          mainAxisAlignment: MainAxisAlignment.center,
          children: [
            IconButton(
              icon: Icon(c.value.isPlaying ? Icons.pause : Icons.play_arrow),
              onPressed: () async {
                c.value.isPlaying ? await c.pause() : await c.play();
                if (mounted) setState(() {});
              },
            ),
            IconButton(
              icon: Icon(c.value.volume > 0 ? Icons.volume_up : Icons.volume_off),
              onPressed: () async {
                await c.setVolume(c.value.volume > 0 ? 0 : 1);
                if (mounted) setState(() {});
              },
            ),
          ],
        ),
      ],
    );
  }
}

class LiveScreen extends StatelessWidget {
  const LiveScreen({super.key, required this.api, required this.camera});
  final Api api;
  final Camera camera;

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(
        title: Text(camera.name),
        actions: [
          TextButton.icon(
            icon: const Icon(Icons.video_library),
            label: const Text('Recordings'),
            onPressed: () => Navigator.of(context).push(MaterialPageRoute(
              builder: (_) => RecordingsScreen(api: api, camera: camera),
            )),
          ),
        ],
      ),
      body: ListView(
        children: [VideoView(api: api, uri: api.liveUri(camera.id), live: true)],
      ),
    );
  }
}
