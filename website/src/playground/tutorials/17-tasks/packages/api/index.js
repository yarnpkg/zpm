const fetchUser = id => fetch(`/users/${id}`).then(response => response.json());
