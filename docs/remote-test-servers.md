# Remote storage test servers

`src/remote/tests.rs` checks SFTP, FTP, WebDAV and S3 against real servers. They're throwaway
Docker containers on this computer only, with test-only sign-ins. Start them, run the checks, then
remove them:

```sh
docker run -d --name wp-sftp -p 127.0.0.1:2222:22 atmoz/sftp tester:testpass:::upload
docker run -d --name wp-ftp -p 127.0.0.1:2121:21 -p 127.0.0.1:21000-21010:21000-21010 \
  -e USERS="tester|testpass" -e ADDRESS=127.0.0.1 delfer/alpine-ftp-server
docker run -d --name wp-webdav -p 127.0.0.1:8088:80 -e AUTH_TYPE=Basic \
  -e USERNAME=tester -e PASSWORD=testpass bytemark/webdav
echo '{"identities":[{"name":"tester","credentials":[{"accessKey":"tester","secretKey":"testpass123"}],"actions":["Admin","Read","Write","List","Tagging"]}]}' > s3.json
docker run -d --name wp-s3 -p 127.0.0.1:8333:8333 -v "$PWD/s3.json:/etc/s3.json:ro" \
  chrislusf/seaweedfs server -dir=/data -s3 -s3.config=/etc/s3.json
curl --aws-sigv4 "aws:amz:us-east-1:s3" --user tester:testpass123 -X PUT http://127.0.0.1:8333/waypoint-test

cargo build --release            # SFTP passwords are asked of the built app (askpass)
cargo test --release remote::tests -- --ignored --test-threads=1

docker rm -f wp-sftp wp-ftp wp-webdav wp-s3
```

The FTP server has no TLS, so FTPS isn't covered here; it's the same code with `--ssl-reqd`.
