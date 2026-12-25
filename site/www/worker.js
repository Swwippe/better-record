// www.better-record.com only leads to better-record.com.
export default {
  fetch(request) {
    const url = new URL(request.url);
    url.protocol = "https:";
    url.hostname = "better-record.com";
    return Response.redirect(url.href, 301);
  },
};
