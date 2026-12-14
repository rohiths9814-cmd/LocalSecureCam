import 'package:flutter_test/flutter_test.dart';
import 'package:localsecurecam/api.dart';

void main() {
  test('server address is tidied up', () {
    expect(Api.normalise('192.168.31.10:8080/'), 'http://192.168.31.10:8080');
    expect(Api.normalise(' https://cam.home '), 'https://cam.home');
  });
}
